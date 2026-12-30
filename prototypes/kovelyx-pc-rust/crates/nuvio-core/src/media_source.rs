//! Security guards for media URLs. These are deliberate deviations from upstream, which has no
//! equivalent checks (see `docs/archive/PARITY_LEDGER.md`, "Security audit fixes").
//!
//! - [`url_carries_credential`] (SEC-02): query parameters that sign a request to a media
//!   server or an OAuth API.
//! - [`is_allowed_player_source`] (SEC-05): what libmpv (`loadfile`, `sub-add`) and the external
//!   player path may open.
//! - [`is_allowed_player_source_in`] / [`trusted_unc_path`] (fix review RSEC-01): the same, plus
//!   files inside a trusted UNC root, the app's own data directory when Windows folder redirection
//!   put it on a file server.

use percent_encoding::percent_decode_str;

/// Query parameter names that carry a media-server or OAuth credential, compared
/// case-insensitively after percent-decoding (`ApiKey` matches `apikey`).
pub const CREDENTIAL_QUERY_PARAMS: &[&str] = &[
    "api_key",
    "apikey",
    "x-plex-token",
    "x-emby-token",
    "x-mediabrowser-token",
    "access_token",
];

/// True when `name` (raw, possibly percent-encoded) is one of [`CREDENTIAL_QUERY_PARAMS`].
pub fn is_credential_query_param(name: &str) -> bool {
    let decoded = percent_decode_str(name).decode_utf8_lossy();
    let name = decoded.trim();
    CREDENTIAL_QUERY_PARAMS
        .iter()
        .any(|param| name.eq_ignore_ascii_case(param))
}

/// True when the query (or a fragment after it) of `url` names a credential parameter, with or
/// without a value.
pub fn url_carries_credential(url: &str) -> bool {
    let Some((_, query)) = url.split_once('?') else {
        return false;
    };
    query
        .split(['&', ';', '#', '?'])
        .filter_map(|pair| pair.split('=').next())
        .any(is_credential_query_param)
}

/// SEC-05: the sources the embedded player and the external player path may open.
///
/// Accepted: `http(s)://` URLs with a host (this covers the app's own loopback servers, which
/// are plain `http://127.0.0.1:<port>` URLs), absolute local paths (`C:\…`, `C:/…`, `/…`) and
/// `file://` URLs whose host is empty or `localhost`.
///
/// Refused: UNC and device paths (`\\host\share`, `//host/share`, `\\?\…`), `file://host/…`
/// (also when the UNC prefix only appears after percent-decoding), relative paths and every
/// other scheme (`edl://`, `ytdl://`, `smb://`, `rtmp://`, `memory://`, …). On Windows, opening a
/// network path sends the user's NTLM hash to that host; other mpv protocols can run helpers.
pub fn is_allowed_player_source(source: &str) -> bool {
    let source = source.trim();
    if source.is_empty() || has_unc_prefix(source) {
        return false;
    }
    if let Some(rest) = strip_drive(source) {
        return starts_with_separator(rest);
    }
    match scheme_of(source) {
        Some(scheme) if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") => {
            web_url_has_host(source)
        }
        Some(scheme) if scheme.eq_ignore_ascii_case("file") => is_local_file_url(source),
        Some(_) => false,
        None => source.starts_with('/'),
    }
}

fn is_separator(character: char) -> bool {
    character == '/' || character == '\\'
}

fn starts_with_separator(value: &str) -> bool {
    value.starts_with(is_separator)
}

/// `\\host`, `//host`, `/\host`, `\/host`: Windows treats both separators alike.
fn has_unc_prefix(value: &str) -> bool {
    let mut characters = value.chars();
    matches!(
        (characters.next(), characters.next()),
        (Some(first), Some(second)) if is_separator(first) && is_separator(second)
    )
}

/// The rest after a Windows drive prefix (`C:`), if `value` starts with one.
fn strip_drive(value: &str) -> Option<&str> {
    let bytes = value.as_bytes();
    (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':').then(|| &value[2..])
}

/// An RFC 3986 scheme of two or more characters before the first `:`.
fn scheme_of(value: &str) -> Option<&str> {
    let (scheme, _) = value.split_once(':')?;
    let mut characters = scheme.chars();
    let valid = scheme.len() >= 2
        && characters.next().is_some_and(|first| first.is_ascii_alphabetic())
        && characters
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.'));
    valid.then_some(scheme)
}

fn web_url_has_host(source: &str) -> bool {
    let Some((_, rest)) = source.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    !host.is_empty() && !host.starts_with(':')
}

/// `file:///C:/x.mkv`, `file:///home/x.mkv` or `file://localhost/…`, never a network share.
fn is_local_file_url(source: &str) -> bool {
    let Some((_, rest)) = source.split_once("://") else {
        return false;
    };
    let Some(slash) = rest.find('/') else {
        return false;
    };
    let (authority, path) = rest.split_at(slash);
    if !(authority.is_empty() || authority.eq_ignore_ascii_case("localhost")) {
        return false;
    }
    // libmpv and `Url::to_file_path` percent-decode the path before it reaches the file system.
    let decoded = percent_decode_str(path).decode_utf8_lossy();
    if has_unc_prefix(&decoded) {
        return false;
    }
    match strip_drive(&decoded[1..]) {
        Some(rest) => rest.is_empty() || starts_with_separator(rest),
        None => true,
    }
}

/// [`is_allowed_player_source`], plus a UNC path or `file://server/share/…` URL inside one of
/// `trusted_unc_roots` (fix review RSEC-01). The app passes its own data directory when Windows
/// folder redirection put it on a file server: the user's profile already signs in to that server,
/// so opening the app's downloads there sends nothing new to anyone.
pub fn is_allowed_player_source_in(source: &str, trusted_unc_roots: &[String]) -> bool {
    is_allowed_player_source(source) || trusted_unc_path(source, trusted_unc_roots).is_some()
}

/// The `\\server\share\…` path of `source` when it is a UNC path or a `file://server/share/…`
/// URL strictly inside one of `trusted_unc_roots` (server, share and folders compared ignoring
/// ASCII case). `None` for anything else, including device paths (`\\?\`, `\\.\`), `.` and
/// `..` segments (also percent-encoded), and URLs with userinfo, a port, a query or a fragment.
pub fn trusted_unc_path(source: &str, trusted_unc_roots: &[String]) -> Option<String> {
    let segments = unc_segments(source)?;
    let trusted = trusted_unc_roots
        .iter()
        .filter_map(|root| unc_segments(root))
        .any(|root| {
            segments.len() > root.len()
                && root
                    .iter()
                    .zip(&segments)
                    .all(|(root, segment)| root.eq_ignore_ascii_case(segment))
        });
    trusted.then(|| format!("\\\\{}", segments.join("\\")))
}

/// The normalized `\\server\share\…` form of `path` when it is a UNC path (not a device path),
/// for use as a trusted root; `None` for a drive or other local path.
pub fn unc_root(path: &str) -> Option<String> {
    unc_segments(path).map(|segments| format!("\\\\{}", segments.join("\\")))
}

/// Server, share and the non-empty folders of a UNC path or of a `file://server/share/…` URL.
fn unc_segments(source: &str) -> Option<Vec<String>> {
    let source = source.trim();
    let path = match source.get(..7) {
        Some(prefix) if prefix.eq_ignore_ascii_case("file://") => {
            let rest = &source[7..];
            let slash = rest.find('/')?;
            let (authority, path) = rest.split_at(slash);
            if authority.is_empty()
                || authority.eq_ignore_ascii_case("localhost")
                || authority.contains(['@', ':', '%', '\\'])
                || path.contains(['?', '#'])
            {
                return None;
            }
            let decoded = percent_decode_str(path).decode_utf8().ok()?;
            format!("//{authority}{decoded}")
        }
        _ => source.to_owned(),
    };
    if !has_unc_prefix(&path) {
        return None;
    }
    let mut parts = path[2..].split(is_separator);
    let server = parts.next()?;
    let share = parts.next()?;
    let folders: Vec<&str> = parts.filter(|part| !part.is_empty()).collect();
    let all = || [server, share].into_iter().chain(folders.iter().copied());
    if server.is_empty() || share.is_empty() || matches!(server, "?" | ".") {
        return None;
    }
    if all().any(|part| matches!(part, "." | "..") || part.contains(['\0', '?', '*'])) {
        return None;
    }
    Some(all().map(str::to_owned).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = r"\\fileserver\profiles$\someone\AppData\Roaming\Kovelyx-Essai";

    fn roots() -> Vec<String> {
        vec![unc_root(ROOT).unwrap()]
    }

    /// Fix review RSEC-01: a download under a roaming `%APPDATA%` that folder redirection moved to
    /// a file server plays (as a path and as the `Url::from_file_path` URI); nothing else on a
    /// network share does.
    #[test]
    fn a_download_under_a_redirected_app_data_directory_is_allowed() {
        let download =
            r"\\fileserver\profiles$\someone\AppData\Roaming\Kovelyx-Essai\downloads\Movie (2024).mkv";
        let uri =
            "file://fileserver/profiles$/someone/AppData/Roaming/Kovelyx-Essai/downloads/Movie%20(2024).mkv";
        assert!(!is_allowed_player_source(download));
        assert!(!is_allowed_player_source(uri));
        assert!(!is_allowed_player_source_in(uri, &[]));
        for source in [
            download,
            uri,
            r"\\FILESERVER\Profiles$\SOMEONE\appdata\roaming\kovelyx-essai\downloads\x.mkv",
        ] {
            assert!(is_allowed_player_source_in(source, &roots()), "{source}");
        }
        assert_eq!(trusted_unc_path(uri, &roots()).as_deref(), Some(download));
        assert_eq!(
            trusted_unc_path(
                "//fileserver/profiles$//someone/AppData/Roaming/Kovelyx-Essai/downloads/x.srt",
                &roots()
            )
            .as_deref(),
            Some(r"\\fileserver\profiles$\someone\AppData\Roaming\Kovelyx-Essai\downloads\x.srt")
        );
        for source in [
            // The root itself, a sibling folder that shares its prefix, outside the root.
            ROOT,
            r"\\fileserver\profiles$\someone\AppData\Roaming\Kovelyx-Essai-other\x.mkv",
            r"\\fileserver\profiles$\someone\AppData\Roaming\Other\x.mkv",
            r"\\fileserver\other$\someone\AppData\Roaming\Kovelyx-Essai\x.mkv",
            r"\\attacker.example\profiles$\someone\AppData\Roaming\Kovelyx-Essai\x.mkv",
            // `..` (raw or percent-encoded) and `.` segments.
            r"\\fileserver\profiles$\someone\AppData\Roaming\Kovelyx-Essai\..\..\x.mkv",
            "file://fileserver/profiles$/someone/AppData/Roaming/Kovelyx-Essai/%2E%2E/x.mkv",
            r"\\fileserver\profiles$\someone\AppData\Roaming\Kovelyx-Essai\.\x.mkv",
            // Device paths, userinfo, port, query, fragment, encoded authority, wildcards.
            r"\\?\UNC\fileserver\profiles$\someone\AppData\Roaming\Kovelyx-Essai\x.mkv",
            r"\\.\UNC\fileserver\profiles$\someone\AppData\Roaming\Kovelyx-Essai\x.mkv",
            "file://user@fileserver/profiles$/someone/AppData/Roaming/Kovelyx-Essai/x.mkv",
            "file://fileserver:445/profiles$/someone/AppData/Roaming/Kovelyx-Essai/x.mkv",
            "file://fileserver/profiles$/someone/AppData/Roaming/Kovelyx-Essai/x.mkv?a=1",
            "file://fileserver/profiles$/someone/AppData/Roaming/Kovelyx-Essai/x.mkv#t",
            "file://%66ileserver/profiles$/someone/AppData/Roaming/Kovelyx-Essai/x.mkv",
            r"\\fileserver\profiles$\someone\AppData\Roaming\Kovelyx-Essai\*.mkv",
            "smb://fileserver/profiles$/someone/AppData/Roaming/Kovelyx-Essai/x.mkv",
        ] {
            assert!(!is_allowed_player_source_in(source, &roots()), "{source}");
        }
    }

    #[test]
    fn only_a_unc_path_is_a_trusted_root() {
        assert_eq!(unc_root(ROOT).as_deref(), Some(ROOT));
        assert_eq!(
            unc_root("//fileserver/profiles$/someone/").as_deref(),
            Some(r"\\fileserver\profiles$\someone")
        );
        for path in [
            r"C:\Users\someone\AppData\Roaming\Kovelyx-Essai",
            "/home/someone/.config/kovelyx-essai",
            r"\\?\UNC\fileserver\share",
            r"\\fileserver",
            "",
        ] {
            assert_eq!(unc_root(path), None, "{path}");
        }
        // An empty or local root trusts nothing more.
        assert!(!is_allowed_player_source_in(
            r"\\fileserver\share\x.mkv",
            &["".into()]
        ));
        assert!(!is_allowed_player_source_in(
            r"\\fileserver\share\x.mkv",
            &[r"C:\Users\someone".into()]
        ));
    }

    #[test]
    fn web_urls_and_loopback_servers_are_allowed() {
        for source in [
            "https://cdn.example.com/movie.mkv",
            "HTTP://192.168.1.20:8096/Videos/1/stream?static=true",
            "http://127.0.0.1:11470/abc/0",
            "http://[::1]:8080/stream",
            "  https://user:pass@example.com/x.mkv  ",
        ] {
            assert!(is_allowed_player_source(source), "{source}");
        }
    }

    #[test]
    fn local_paths_and_local_file_urls_are_allowed() {
        for source in [
            r"C:\Videos\movie.mkv",
            "D:/Videos/movie.mkv",
            "/home/user/movie.mkv",
            "/path/with:colon.mkv",
            "file:///C:/Videos/My%20Movie.mkv",
            "file:///home/user/movie.mkv",
            "FILE://localhost/C:/Videos/movie.mkv",
            "file://LOCALHOST/home/user/movie.mkv",
        ] {
            assert!(is_allowed_player_source(source), "{source}");
        }
    }

    #[test]
    fn network_shares_are_refused() {
        for source in [
            r"\\host\share\movie.mkv",
            "//host/share/movie.mkv",
            r"/\host\share\movie.mkv",
            r"\/host/share/movie.mkv",
            r"\\?\C:\Videos\movie.mkv",
            r"\\.\pipe\mpv",
            "file://host/share/movie.mkv",
            "file://192.168.1.5/share/movie.mkv",
            "file:////host/share/movie.mkv",
            "file://///host/share/movie.mkv",
            "file:///%5C%5Chost/share/movie.mkv",
            "file:///%2F%2Fhost/share/movie.mkv",
            r"file:///\\host\share\movie.mkv",
            r"file://\\host\share\movie.mkv",
            "smb://host/share/movie.mkv",
        ] {
            assert!(!is_allowed_player_source(source), "{source}");
        }
    }

    #[test]
    fn other_schemes_and_relative_paths_are_refused() {
        for source in [
            "",
            "   ",
            "edl://%20%https://a.example/x.mkv",
            "ytdl://https://www.youtube.com/watch?v=abc",
            "rtmp://live.example.com/app/stream",
            "rtsp://camera.local/stream",
            "ftp://files.example.com/movie.mkv",
            "memory://#EXTM3U",
            "av://lavfi:sine",
            "lavf://https://a.example/x.mkv",
            "fd://0",
            "magnet:?xt=urn:btih:abc",
            "torrent://abc",
            "javascript:alert(1)",
            "http:/example.com/x.mkv",
            r"http:\\example.com\x.mkv",
            "https:///x.mkv",
            "http://:8080/x.mkv",
            "file:/C:/Videos/movie.mkv",
            "movie.mkv",
            r"Videos\movie.mkv",
            "C:movie.mkv",
            "-",
        ] {
            assert!(!is_allowed_player_source(source), "{source}");
        }
    }

    #[test]
    fn credential_query_params_are_detected_case_insensitively() {
        for url in [
            "http://192.168.1.20:8096/Videos/1/stream?static=true&api_key=secret",
            "https://media.example.com/videos/1/master.m3u8?MediaSourceId=ms1&ApiKey=secret",
            "http://192.168.1.20:32400/library/parts/5/file.mkv?X-Plex-Token=secret",
            "http://emby.local/Videos/1/stream?x-emby-token=secret",
            "http://emby.local/Videos/1/stream?X-MediaBrowser-Token=secret",
            "https://api.example.com/file?ACCESS_TOKEN=secret",
            "http://emby.local/Videos/1/stream?api%5Fkey=secret",
            "http://emby.local/Videos/1/stream?a=1;api_key=secret",
            "http://emby.local/Videos/1/stream?api_key",
        ] {
            assert!(url_carries_credential(url), "{url}");
        }
        for url in [
            "https://cdn.example.com/movie.mkv",
            "http://192.168.1.20:8096/video?static=true&mediaSourceId=ms1",
            "https://cdn.example.com/api_key/movie.mkv",
            "https://cdn.example.com/movie.mkv?my_api_key_hint=1&token=abc",
        ] {
            assert!(!url_carries_credential(url), "{url}");
        }
    }
}
