//! What a log line may show. Testers post `nuvio-rs.log` in public, so the app's logger passes
//! every line through [`redact_line`] whatever module or library wrote it, and [`protect`] names
//! the values only this user has (a Usenet server, a media server account), which no pattern can
//! recognise in free text.
//!
//! The rules prefer hiding too much: a masked word costs a detail, a missed one costs an account.
//! What stays readable on purpose: the scheme and host of a URL, addresses of the local network,
//! title ids (`tt…`, `tmdb:…`, `kitsu:…`), addon and indexer names, and timings. Release names pass
//! through here whole and are replaced afterwards by [`crate::log_releases`].

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{OnceLock, PoisonError, RwLock};

use regex::{Captures, Regex};

const REDACTED: &str = "<redacted>";

struct Patterns {
    scheme: Regex,
    host: Regex,
    encoded_url: Regex,
    encoded_config: Regex,
    header: Regex,
    bearer: Regex,
    jwt: Regex,
    email: Regex,
    named: Regex,
    query: Regex,
    spoken: Regex,
    long_token: Regex,
    uuid: Regex,
    ipv4: Regex,
    ipv6: Regex,
    user_folder: Regex,
    media_folder: Regex,
}

/// A value after a credential's name: quoted (also as an escaped string inside another one), or up
/// to the next separator. An unclosed quote runs to the end of the line.
const VALUE: &str = r#"\\+"[^"\\]*(?:\\+")?|"(?:[^"\\]|\\.)*"?|'[^']*'?"#;
/// Between a name and its value: `=`, `:`, `=>`, with the name quoted or not, and the comma of a
/// header list printed with `{:?}` (`("X-Api-Key", "…")`).
const SEPARATOR: &str = r#"\\*["'`]?\s*(?:=>|=|:)\s*|\\*["'`]\s*,\s*"#;

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let regex = |pattern: &str| Regex::new(pattern).expect("log privacy pattern");
        Patterns {
            scheme: regex(r"(?i)\b(?:[a-z][a-z0-9+.\-]{1,15}://|magnet:\?)"),
            host: regex(r"(?i)^(?:\[[0-9a-z:.%]+\]|[\p{L}\p{N}_.\-]*)(?::\d{0,5})?$"),
            // `https%3A%2F%2F…`, also encoded twice (`%253A`) or only in part (`https:%2F%2F`).
            encoded_url: regex(
                r#"(?i)\b[a-z][a-z0-9+.\-]{1,15}(?::|%(?:25)*3a)(?:%(?:25)*2f){2}[^\s"'<>]*"#,
            ),
            // An addon configuration: encoded JSON as a path segment or a value.
            encoded_config: regex(r#"(?i)[^\s"'<>/=]*%(?:25)*(?:7b|22)[^\s"'<>]*"#),
            // The whole value: a cookie or a digest holds several parameters.
            header: regex(&format!(
                r#"(?i)\b((?:proxy-)?authorization|(?:set-)?cookie)({SEPARATOR})(?:{VALUE}|[^\r\n]+)"#
            )),
            bearer: regex(r#"(?i)\b(bearer|basic)\s+[a-z0-9._~+/=\-]{8,}"#),
            jwt: regex(r"\beyJ[A-Za-z0-9_\-]{6,}\.[A-Za-z0-9_\-]{6,}\.[A-Za-z0-9_\-]*"),
            email: regex(r"(?i)\b[a-z0-9._%+\-]+(?:@|%(?:25)*40)[a-z0-9.\-]+\.[a-z]{2,}\b"),
            // `name=value`, `"name":"value"`, `name: Some("value")` for any credential-like name.
            named: regex(&format!(
                r#"(?i)\b([a-z0-9_\-]*(?:api[_\-]?key|token|secret|password|passwd|passphrase|passkey|auth|authorization|session|sig|signature|key|credentials?|info_?hash)|(?:[a-z0-9]+[_\-])*(?:pass|pwd|user|user_?name|login|e?mail|pin|(?:user|device|party|room|invite)_?code|user_?id|account_?(?:id|name)|profile_?name))({SEPARATOR})(?:Some\()?({VALUE}|[^\s&;,'"<>)\]}}]+)"#
            )),
            // A query without its URL (`/api?t=get&r=…`).
            query: regex(r#"(?i)([?&][a-z0-9_.\-]+=)[^\s&"'<>]+"#),
            // `Invalid token abc123…`: only a value with a digit, so prose stays.
            spoken: regex(
                r#"(?i)\b((?:digest|token|api[ _\-]?key|passkey|passcode|password|secret|credentials?|username|login)\s+(?:is\s+|was\s+)?\\*["'`]?)([a-z0-9._~+/=\-]{8,})"#,
            ),
            long_token: regex(r"[A-Za-z0-9_\-]{20,}={0,2}"),
            uuid: regex(r"(?i)\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b"),
            // `203.0.114.25`, and a server name that spells its address (`203-0-114-25.…`).
            ipv4: regex(
                r"\b(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})\b|\b(\d{1,3})-(\d{1,3})-(\d{1,3})-(\d{1,3})\.",
            ),
            ipv6: regex(r"(?i)[0-9a-f]{1,4}:[0-9a-f:]*:[0-9a-f:]*"),
            // `C:\Users\<name>`, `/home/<name>`, `/var/home/<name>`, `/Users/<name>`: with a
            // folder below, the name may hold spaces.
            user_folder: regex(
                r#"(?i)(^|[^a-z0-9_.~/\\\-])(?:[a-z]:(?:\\+|/)(?:users|documents and settings)(?:\\+|/)|(?:/var)?/home/|/users/|/mnt/[a-z]/users/)(?:[^\\/"'<>|:*?\r\n]{1,64}(\\+|/)|[^\\/\s"'<>|:*?,;)]+)"#,
            ),
            media_folder: regex(
                r#"(^|[^A-Za-z0-9_.~/\-])((?:/run)?/media/)(?:[^/"'<>|:*?\r\n]{1,64}(/)|[^/\s"'<>|:*?,;)]+)"#,
            ),
        }
    })
}

/// Whether a quote or bracket followed by `next` is part of a URL (`/o'brien/`) and not its end.
fn continues_url(next: Option<char>) -> bool {
    next.is_some_and(|next| next.is_alphanumeric() || matches!(next, '/' | '%' | '_' | '-' | '='))
}

/// Where the URL whose text after `scheme://` starts at `start` ends. Braces and brackets hold an
/// addon's JSON configuration, with its quotes and spaces; a raw URL may hold an apostrophe.
fn url_end(line: &str, start: usize) -> usize {
    let mut depth = 0usize;
    let mut chars = line[start..].char_indices().peekable();
    while let Some((offset, character)) = chars.next() {
        let at = start + offset;
        let next = chars.peek().map(|(_, next)| *next);
        let ends = match character {
            '\r' | '\n' => true,
            '{' | '[' => {
                depth += 1;
                false
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                false
            }
            _ if depth > 0 => false,
            '<' if line[at..].starts_with(REDACTED) => true,
            '"' | '\'' | '`' | '<' | '>' => !continues_url(next),
            // The closing quote of a string inside another one (`\"`).
            '\\' => matches!(next, Some('"' | '\'')) && !continues_url(line[at..].chars().nth(2)),
            _ => character.is_whitespace(),
        };
        if ends {
            return at;
        }
    }
    line.len()
}

/// `authority/rest` of a URL as the log shows it: the host, without userinfo, path or query.
fn redacted_authority(text: &str) -> String {
    let split = text.find(['/', '?', '#', '\\']).unwrap_or(text.len());
    let (authority, rest) = text.split_at(split);
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    // Prose after a bare host: `https://host.example:443: refused`.
    let (host, tail) = if rest.is_empty() {
        let bare = host.trim_end_matches(['.', ',', ';', ':', ')', ']', '}', '!']);
        // The bracket of `[::1]` belongs to the host.
        let bare = if bare.starts_with('[') && host[bare.len()..].starts_with(']') {
            &host[..=bare.len()]
        } else {
            bare
        };
        host.split_at(bare.len())
    } else {
        (host, rest)
    };
    // `user:pa/ss@host`: a password with a separator in it makes its user look like the host.
    let cut_credentials = !authority.contains('@') && authority.contains(':') && rest.contains('@');
    if cut_credentials || !patterns().host.is_match(host) {
        return REDACTED.to_owned();
    }
    if rest.is_empty() || rest == "/" {
        format!("{host}{tail}")
    } else {
        format!("{host}/{REDACTED}")
    }
}

fn redact_urls(line: &str) -> String {
    let mut output = String::with_capacity(line.len());
    let mut copied = 0;
    while let Some(found) = patterns().scheme.find_at(line, copied) {
        if found.as_str().ends_with('?') {
            output.push_str(&line[copied..found.end() - 1]);
            output.push_str(REDACTED);
            copied = url_end(line, found.end());
            continue;
        }
        output.push_str(&line[copied..found.end()]);
        let mut start = found.end();
        // Userinfo another layer already replaced.
        if line[start..].starts_with("<redacted>@") {
            start += "<redacted>@".len();
        }
        let end = url_end(line, start);
        output.push_str(&redacted_authority(&line[start..end]));
        copied = end;
    }
    output.push_str(&line[copied..]);
    output
}

/// A line of a media library that quotes a source as it was given (libmpv): an unquoted URL may
/// hold raw spaces, so it runs to the end of the line.
pub fn redact_source_line(line: &str) -> String {
    let Some(found) = patterns().scheme.find(line) else {
        return redact_line(line);
    };
    if line[..found.start()].ends_with(['\'', '"', '`']) {
        return redact_line(line);
    }
    let (first, others) = line.split_once(['\r', '\n']).unwrap_or((line, ""));
    if found.end() > first.len() {
        return redact_line(line);
    }
    let (head, url) = first.split_at(found.end());
    // Encoded as one word, the whole tail goes where the URL's path goes.
    let mut redacted = redact_line(&format!(
        "{head}{}",
        url.split_whitespace().collect::<Vec<_>>().join("%20")
    ));
    if !others.is_empty() {
        redacted.push('\n');
        redacted.push_str(&redact_source_line(others));
    }
    redacted
}

fn redact_named(captures: &Captures<'_>) -> String {
    let (name, separator, value) = (&captures[1], &captures[2], &captures[3]);
    let bare = value.trim_matches(['"', '\'', '\\']);
    let kept = bare.is_empty()
        || matches!(bare, "None" | "null" | "true" | "false")
        // A module path (`auth::Shell`), not `auth: …`.
        || (separator == ":" && value.starts_with(':'));
    if kept {
        captures[0].to_owned()
    } else {
        format!("{name}{separator}{REDACTED}")
    }
}

/// A key, hash or encoded configuration with no name beside it: long, with letters and digits in
/// one run. Words joined by dashes or underscores (a release name, a build name) stay.
fn is_long_token(text: &str) -> bool {
    text.split(['_', '-', '=']).any(|run| {
        run.len() >= 20
            && run.bytes().any(|byte| byte.is_ascii_digit())
            && run.bytes().any(|byte| byte.is_ascii_alphabetic())
            // Graphics interfaces (`ID3D11VideoProcessorEnumerator1`).
            && !run.contains("D3D")
            && !run.contains("DXGI")
    })
}

fn is_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            let [first, second, ..] = address.octets();
            address.is_private()
                || address.is_loopback()
                || address.is_link_local()
                || address.is_unspecified()
                || first == 0
                || first >= 224
                || (first == 100 && (64..128).contains(&second))
        }
        // Global unicast is the only range that names a connection.
        IpAddr::V6(address) => address.segments()[0] & 0xe000 != 0x2000,
    }
}

fn redact_ipv4(captures: &Captures<'_>) -> String {
    let dashed = captures.get(5).is_some();
    let first = if dashed { 5 } else { 1 };
    let octets: Option<Vec<u8>> = (first..first + 4)
        .map(|group| captures[group].parse().ok())
        .collect();
    match octets.as_deref() {
        Some(&[a, b, c, d]) if !is_local(Ipv4Addr::new(a, b, c, d).into()) => {
            if dashed { "<ip>." } else { "<ip>" }.to_owned()
        }
        _ => captures[0].to_owned(),
    }
}

fn redact_ipv6(captures: &Captures<'_>) -> String {
    match captures[0].parse::<Ipv6Addr>() {
        Ok(address) if !is_local(address.into()) => "<ip>".to_owned(),
        _ => captures[0].to_owned(),
    }
}

/// Redacts one log line: URLs to `scheme://host/<redacted>` (userinfo dropped), magnet links,
/// encoded URLs and configurations, credentials by name or by shape, e-mail addresses, public
/// addresses, personal folders, and every value given to [`protect`].
pub fn redact_line(line: &str) -> String {
    let patterns = patterns();
    // Before the patterns: the passwords that hold a character they stop at.
    let line = replace_protected(line, |value| value.breaks_patterns);
    let line = redact_urls(&line);
    let line = patterns.encoded_url.replace_all(&line, "<redacted-url>");
    let line = patterns.encoded_config.replace_all(&line, REDACTED);
    let line = patterns.header.replace_all(&line, "$1$2<redacted>");
    let line = patterns.jwt.replace_all(&line, "<redacted-jwt>");
    let line = patterns.bearer.replace_all(&line, "$1 <redacted>");
    let line = patterns.email.replace_all(&line, "<redacted-email>");
    let line = patterns.named.replace_all(&line, redact_named);
    let line = patterns.query.replace_all(&line, "$1<redacted>");
    let line = patterns.spoken.replace_all(&line, |captures: &Captures<'_>| {
        if captures[2].bytes().any(|byte| byte.is_ascii_digit()) {
            format!("{}{REDACTED}", &captures[1])
        } else {
            captures[0].to_owned()
        }
    });
    let line = patterns.uuid.replace_all(&line, "<redacted-id>");
    let line = patterns.long_token.replace_all(&line, |captures: &Captures<'_>| {
        if is_long_token(&captures[0]) {
            "<redacted-token>".to_owned()
        } else {
            captures[0].to_owned()
        }
    });
    let line = patterns.ipv4.replace_all(&line, redact_ipv4);
    let line = patterns.ipv6.replace_all(&line, redact_ipv6);
    let line = patterns.user_folder.replace_all(&line, "$1~$2");
    let line = patterns.media_folder.replace_all(&line, "$1$2<user>$3");
    replace_protected(&line, |_| true)
}

/// What a protected value is; the log shows `<server>`, `<user>` or `<secret>` instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Private {
    Server,
    User,
    Secret,
}

impl Private {
    fn placeholder(self) -> &'static str {
        match self {
            Self::Server => "<server>",
            Self::User => "<user>",
            Self::Secret => "<secret>",
        }
    }
}

struct Protected {
    /// ASCII lowercase except for a secret: servers echo names in another case.
    needle: String,
    kind: Private,
    /// A secret with a space, a quote or a separator in it, where a pattern ends a value.
    breaks_patterns: bool,
}

fn protected() -> &'static RwLock<Vec<Protected>> {
    static PROTECTED: RwLock<Vec<Protected>> = RwLock::new(Vec::new());
    &PROTECTED
}

/// Account names that identify nobody and appear in ordinary lines.
const COMMON_NAMES: [&str; 12] = [
    "admin", "default", "guest", "home", "info", "local", "media", "nuvio", "root", "server", "test", "user",
];

/// Hides `value` from every later log line of this process. Values too short or too common to
/// mean anything alone, and addresses of the local network, are left out.
pub fn protect(kind: Private, value: &str) {
    let value = value.trim();
    if value.chars().count() < 4 {
        return;
    }
    let lower = value.to_ascii_lowercase();
    let ignored = match kind {
        Private::Server => {
            lower == "localhost"
                || lower
                    .trim_matches(['[', ']'])
                    .parse::<IpAddr>()
                    .is_ok_and(is_local)
        }
        Private::User => COMMON_NAMES.contains(&lower.as_str()),
        Private::Secret => false,
    };
    if ignored {
        return;
    }
    let needle = if kind == Private::Secret {
        value.to_owned()
    } else {
        lower
    };
    let known = |values: &[Protected]| {
        values
            .iter()
            .any(|known| known.kind == kind && known.needle == needle)
    };
    if known(&protected().read().unwrap_or_else(PoisonError::into_inner)) {
        return;
    }
    let mut values = protected().write().unwrap_or_else(PoisonError::into_inner);
    if !known(&values) {
        let breaks_patterns = kind == Private::Secret
            && needle.contains(|character: char| {
                character.is_whitespace() || "&;,'\"`<>()[]{}\\".contains(character)
            });
        values.push(Protected {
            needle,
            kind,
            breaks_patterns,
        });
        // The longest first: a password may hold the account name.
        values.sort_by_key(|value| std::cmp::Reverse(value.needle.len()));
    }
}

/// Protects the server, user and password of `scheme://user:password@host:port/…`, as given and
/// decoded: a Usenet server an addon sent, a media server's address.
pub fn protect_server_url(url: &str) {
    let Ok(parsed) = reqwest::Url::parse(url.trim()) else {
        return;
    };
    if let Some(host) = parsed.host_str() {
        protect(Private::Server, host);
    }
    for (kind, value) in [
        (Private::User, parsed.username()),
        (Private::Secret, parsed.password().unwrap_or_default()),
    ] {
        protect(kind, value);
        protect(kind, &percent_decoded(value));
    }
}

fn percent_decoded(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let hex = (bytes[index] == b'%')
            .then(|| value.get(index + 1..index + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        decoded.push(hex.unwrap_or(bytes[index]));
        index += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn replace_protected(line: &str, applies: impl Fn(&Protected) -> bool) -> String {
    let values = protected().read().unwrap_or_else(PoisonError::into_inner);
    let mut line = line.to_owned();
    for value in values.iter().filter(|value| applies(value)) {
        // ASCII lowercase keeps every byte offset.
        let searched = |line: &str| {
            if value.kind == Private::Secret {
                line.to_owned()
            } else {
                line.to_ascii_lowercase()
            }
        };
        let mut haystack = searched(&line);
        let mut start = 0;
        while let Some(found) = haystack[start..].find(&value.needle) {
            let at = start + found;
            let end = at + value.needle.len();
            let joined = |inside: Option<char>, outside: Option<char>| {
                inside.is_some_and(char::is_alphanumeric) && outside.is_some_and(char::is_alphanumeric)
            };
            // Part of a longer word (another value), or of a placeholder.
            if (haystack[..at].ends_with('<') && haystack[end..].starts_with('>'))
                || joined(value.needle.chars().next(), haystack[..at].chars().next_back())
                || joined(value.needle.chars().next_back(), haystack[end..].chars().next())
            {
                start = at + value.needle.chars().next().map_or(1, char::len_utf8);
                continue;
            }
            line.replace_range(at..end, value.kind.placeholder());
            haystack = searched(&line);
            start = at + value.kind.placeholder().len();
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines a tester's log needs: they say what happened and hold nothing private.
    #[test]
    fn useful_lines_stay_readable() {
        for line in [
            "[2026-12-21T22:10:10.717Z WARN  nuvio_desktop::auth] refresh failed: timed out",
            "search series tt0903747:1:2 addon 2/3 answered: 412 streams in 1832 ms",
            "search anime kitsu:12345:7, mal:5114:3 and tmdb:2345:1:2",
            "open failed release=release-4e4904f3 resolution=1080p size=5000000000 from=\"Addon\" kind=missing_articles error=-",
            "release Show_Name_S01E02_1080p_WEB_DL_DDP5_1_H_264_GROUP ready",
            "engine usenet-desktop-7aa1cabcf859a259 started in 81 ms",
            "ID3D11VideoProcessorEnumerator1 failed: 0x80070057, hwdec=d3d11va-copy",
            "WebView2 131.0.2903.112, libmpv 0.39.0, Windows 10.0.26300, driver 31.0.101.5590",
            "https://media.example:32400 and http://192.168.1.20:8096: connection refused",
            "dial tcp 192.168.1.20:32400: connectex: refused; [::1]:8080 and [fe80::1]:80",
            "token: None, password: null, key=false, api_key=\"\"",
            "the profile key 1 is active; token refresh in 30 s; invalid password entered",
            "mpv_error code=-13 message=Failed to open the stream (HTTP 404)",
            "at 12:34:56.789 position=0:12:01 ratio 1:2:3 https:<redacted>",
            "https://host.example/<redacted> answered 200",
            "D:\\Media\\Movies\\x.mkv and /mnt/disk/media/x.mkv",
        ] {
            assert_eq!(redact_line(line), line);
        }
    }

    #[test]
    fn a_line_is_redacted_the_same_twice() {
        for line in [
            "nntps://jane:pa/ss@news.example:563 refused",
            r#"get "https://addon.example/{"k":"v"}/manifest.json" failed"#,
            "Cookie: a=b1; c=d2",
            "magnet:?xt=urn:btih:0a1b2c3d4e5f60718293a4b5c6d7e8f901234567&dn=x failed",
            "dial tcp 203.0.114.25:563",
        ] {
            let once = redact_line(line);
            assert_eq!(redact_line(&once), once);
        }
    }

    /// LOG-07: free text names a server or an account with no pattern to recognise it by.
    #[test]
    fn protected_values_are_hidden_in_free_text() {
        protect(Private::Server, "News.Reader-One.example");
        protect(Private::User, "Jane.Roe-One");
        protect(Private::Secret, "pa ss&w0rd One");
        protect(Private::Secret, "secret");
        protect_server_url("nntps://sam%2Bone:s3c%2Fr3t-One@reader-two.example:563/20?priority=1");
        for (line, expected) in [
            (
                "server-1: dial tcp: lookup news.reader-one.example: no such host",
                "server-1: dial tcp: lookup <server>: no such host",
            ),
            (
                "281 welcome jane.roe-one, JANE.ROE-ONE",
                "281 welcome <user>, <user>",
            ),
            ("tried pa ss&w0rd One.", "tried <secret>."),
            (
                "reader-two.example refused sam+one / sam%2Bone with s3c/r3t-One",
                "<server> refused <user> / <user> with <secret>",
            ),
            (
                "https://news.reader-one.example:443/x failed",
                "https://<server>:443/<redacted> failed",
            ),
            // Another word that only contains the value.
            ("xjane.roe-one jane.roe-ones", "xjane.roe-one jane.roe-ones"),
        ] {
            assert_eq!(redact_line(line), expected);
        }
    }

    #[test]
    fn local_common_and_short_values_are_not_protected() {
        protect(Private::Server, "localhost");
        protect(Private::Server, "192.168.1.77");
        protect(Private::Server, "[::1]");
        protect(Private::User, "Info");
        protect(Private::Secret, "abc");
        protect(Private::User, " ");
        let line = "[INFO x] localhost 192.168.1.77 [::1] abc";
        assert_eq!(redact_line(line), line);
    }

    /// LOG-02: libmpv prints the URL it was given, spaces included.
    #[test]
    fn a_source_line_hides_an_unquoted_url_with_spaces() {
        for (line, expected) in [
            (
                "Failed to open https://files.example/My Movie k3ySPC111/x.mkv.",
                "Failed to open https://files.example/<redacted>",
            ),
            (
                "Opening 'https://files.example/a/k3ySPC222.ts' for reading",
                "Opening 'https://files.example/<redacted>' for reading",
            ),
            (
                "Failed to open https://files.example/a b1\nnext https://files.example/c d2",
                "Failed to open https://files.example/<redacted>\nnext https://files.example/<redacted>",
            ),
            ("HTTP error 404 Not Found", "HTTP error 404 Not Found"),
            (
                "lines\nhttps://files.example/a",
                "lines\nhttps://files.example/<redacted>",
            ),
        ] {
            assert_eq!(redact_source_line(line), expected);
        }
    }

    /// SEC-10: libmpv warning/error lines quote the stream URL when a load fails.
    #[test]
    fn log_text_hides_credentials_and_userinfo() {
        let lines = [
            (
                "Opening 'http://192.168.1.20:8096/Videos/1/stream?static=true&api_key=secret' failed",
                "Opening 'http://192.168.1.20:8096/<redacted>",
            ),
            (
                "Failed to open https://user:secret@cdn.example.com/x.mkv.",
                "Failed to open https://cdn.example.com/<redacted>",
            ),
            (
                "rtmp://user:secret@live.example.com/app/stream: connection refused",
                "rtmp://live.example.com/<redacted>",
            ),
            (
                "GET /Videos/1/stream?static=true&ApiKey=secret&tag=abc HTTP/1.1",
                "GET /Videos/1/stream?static=<redacted>&ApiKey=<redacted>&tag=<redacted> HTTP/1.1",
            ),
            (
                "hls: segment /library/parts/5/file.ts?X-Plex-Token=secret, retrying",
                "hls: segment /library/parts/5/file.ts?X-Plex-Token=<redacted>, retrying",
            ),
            (
                "x-emby-token=secret=more access_token=secret api%5Fkey=secret",
                "x-emby-token=<redacted> access_token=<redacted> api%5Fkey=<redacted>",
            ),
        ];
        for (line, expected) in lines {
            let redacted = redact_source_line(line);
            assert!(!redacted.contains("secret"), "{redacted}");
            assert!(redacted.starts_with(expected), "{redacted}");
        }
        // Fix review RSEC-02: the player accepts the scheme in any case, so does the redaction.
        for line in [
            "Failed to open HTTPS://cdn.example.com/secret/config/movie.mkv.",
            "[ffmpeg] Http://user:secret@cdn.example.com/x.mkv",
        ] {
            let redacted = redact_source_line(line);
            assert!(!redacted.contains("secret"), "{redacted}");
            assert!(redacted.contains("<redacted>"), "{redacted}");
        }
        for line in [
            "Using hardware decoding (d3d11va).",
            "cache: size=1 name=value a==b",
            "",
        ] {
            assert_eq!(redact_source_line(line), line);
        }
    }
}
