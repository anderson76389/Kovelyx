//! SEC-10 / fix review RSEC-02 regression tests (2026-12-18): libmpv/FFmpeg log lines at the levels
//! the port requests (`info` and above) never keep a credential. Fixture secrets only.

use nuvio_net::log_privacy::redact_source_line;

const SECRET: &str = "fixture-secret-123";

#[test]
fn quoted_bracketed_and_cased_urls_and_bare_credentials_are_redacted() {
    for line in [
        format!("[cplayer] Playing: https://cdn.example.com/{SECRET}/movie.mkv"),
        format!("[ffmpeg] Failed to open 'https://cdn.example.com/x.mkv?api_key={SECRET}'."),
        format!("[stream] Failed to open \"http://192.168.1.20:8096/Videos/1/stream?ApiKey={SECRET}\"."),
        format!("[ffmpeg] https: <https://user:{SECRET}@cdn.example.com/x.mkv>"),
        format!("[ffmpeg/demuxer] hls: (https://cdn.example.com/{SECRET}/seg1.ts) failed"),
        format!("[ffmpeg] HTTPS://user:{SECRET}@cdn.example.com/x.mkv"),
        format!("[ffmpeg] HTTPS://cdn.example.com/{SECRET}/movie.mkv"),
        format!("[stream] Failed to open HtTp://cdn.example.com/{SECRET}/movie.mkv."),
        format!("[ffmpeg] X-Plex-Token={SECRET}"),
        format!("[ffmpeg] api_key={SECRET}&static=true"),
    ] {
        let redacted = redact_source_line(&line);
        assert!(!redacted.contains(SECRET), "{line} -> {redacted}");
    }
}
