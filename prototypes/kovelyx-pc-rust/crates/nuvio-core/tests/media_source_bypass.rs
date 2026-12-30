//! SEC-05 regression tests from the security fix review (2026-12-18): bypass attempts against the
//! player allow-list, and the legitimate sources it must keep. Pure functions: nothing here
//! touches the file system or the network.

use nuvio_core::media_source::is_allowed_player_source;

#[test]
fn unc_device_and_mixed_separator_forms_are_refused() {
    for source in [
        // Win32 device and UNC namespaces, every separator mix.
        r"\\?\UNC\host\share\movie.mkv",
        r"\\.\UNC\host\share\movie.mkv",
        r"\\?\C:\Videos\movie.mkv",
        "//?/UNC/host/share/movie.mkv",
        "//./UNC/host/share/movie.mkv",
        r"/\?\UNC\host\share\movie.mkv",
        r"\/.\UNC\host\share\movie.mkv",
        r"\??\UNC\host\share\movie.mkv",
        r"\??\C:\Videos\movie.mkv",
        r"\\host@SSL\DavWWWRoot\movie.mkv",
        r"\\host@8080\share\movie.mkv",
        "  \t\\\\host\\share\\movie.mkv",
        "\"\\\\host\\share\\movie.mkv\"",
        // file:// URLs: host, userinfo, port, percent-encoding (both cases), mixed slashes.
        "file://host/share/movie.mkv",
        "FILE://HOST/share/movie.mkv",
        "file://user@host/share/movie.mkv",
        "file://@/C:/movie.mkv",
        "file://localhost:445/C:/movie.mkv",
        "file://localhost//host/share/movie.mkv",
        "file://localhost/%5C%5Chost/share/movie.mkv",
        "file://localhost/%5c%5chost/share/movie.mkv",
        "file://%5C%5Chost/share/movie.mkv",
        "file://%6Cocalhost/C:/movie.mkv",
        "file:///%5c%5chost/share/movie.mkv",
        "file:///%2f%2fhost/share/movie.mkv",
        "file:///%5C%3F%5CUNC%5Chost%5Cshare%5Cmovie.mkv",
        r"file:///\\?\UNC\host\share\movie.mkv",
        r"file:///\/host/share/movie.mkv",
        r"file:/\host/share/movie.mkv",
        r"file:\\host\share\movie.mkv",
        r"file://host\share/movie.mkv",
        "file:////?/UNC/host/share/movie.mkv",
        // Web URLs without a real host.
        r"http://\\host\share\movie.mkv",
        r"https:\\host\movie.mkv",
        "http://@/movie.mkv",
    ] {
        assert!(!is_allowed_player_source(source), "{source}");
    }
}

#[test]
fn legitimate_sources_stay_allowed() {
    for source in [
        // Addon streams with odd but valid URLs.
        "http://[2001:db8::1]:8080/stream/movie.mkv",
        "https://[fe80::1%25eth0]/movie.mkv",
        "https://cdn.example.com:8443/a%20b/movie%2Emkv?sig=a%2Fb&exp=1#t=10",
        "https://user:pass@cdn.example.com/movie.mkv",
        "HTTPS://CDN.EXAMPLE.COM/MOVIE.MKV",
        "https://cdn.example.com/path//double//slashes.mkv",
        "https://cdn.example.com/%5C%5Chost/movie.mkv",
        // The port's own loopback servers (P2P route, local addons).
        "http://127.0.0.1:11470/0123456789abcdef0123456789abcdef01234567/0",
        "http://localhost:18080/movie.mkv",
        "http://[::1]:11470/abc/1",
        // Local files and downloads, as paths and as `Url::from_file_path` gives them.
        r"C:\Users\someone\AppData\Roaming\Kovelyx-Essai\downloads\Movie (2024).mkv",
        "C:/Users/someone/Videos/movie.mkv",
        "file:///C:/Users/someone/AppData/Roaming/Kovelyx-Essai/downloads/Movie%20(2024).mkv",
        "file:///C:/Videos/%E2%9C%93%20movie.mkv",
        "file:///home/someone/.config/kovelyx-essai/downloads/movie.mkv",
        "/home/someone/movie.mkv",
        // A mapped network drive is the user's own choice and stays a drive path.
        r"Z:\Media\movie.mkv",
    ] {
        assert!(is_allowed_player_source(source), "{source}");
    }
}

/// Paths the allow-list accepts that only look odd: none of them is a UNC or device path once
/// Windows normalizes it (a rooted `/??/` is `C:\??\…`, an invalid name, and a doubled separator
/// after a drive stays on that drive).
#[test]
fn odd_but_local_forms_are_allowed() {
    for source in [
        "/??/UNC/host/share/movie.mkv",
        "C://host/share/movie.mkv",
        r"C:\\host\share\movie.mkv",
        "file:///C://host/share/movie.mkv",
        "file:///C:%5C%5Chost/share/movie.mkv",
    ] {
        assert!(is_allowed_player_source(source), "{source}");
    }
}
