//! `UsenetEngineUrls.kt`: the engine's loopback URLs, recognised by the ports it served on.

use std::collections::VecDeque;
use std::sync::{LazyLock, Mutex};

use regex::Regex;

const MAX_PORTS: usize = 8;

static PORTS: Mutex<VecDeque<u16>> = Mutex::new(VecDeque::new());
static SESSION_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^http://127\.0\.0\.1:(\d{1,5})/stream/[0-9a-f]{48}/").expect("session url")
});
static SUBTITLE_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^http://127\.0\.0\.1:(\d{1,5})/subtitle/[0-9a-f]{48}/").expect("subtitle url")
});

fn ports() -> std::sync::MutexGuard<'static, VecDeque<u16>> {
    PORTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Remembers a port the engine served on; the last eight count.
pub fn remember(port: u16) {
    let mut ports = ports();
    ports.retain(|known| *known != port);
    ports.push_back(port);
    while ports.len() > MAX_PORTS {
        ports.pop_front();
    }
}

pub fn is_session(url: &str) -> bool {
    matches(&SESSION_URL, url)
}

pub fn is_subtitle(url: &str) -> bool {
    matches(&SUBTITLE_URL, url)
}

/// The player URL for a session `path` the engine returned, "/stream/<id>/<name>". A disc clip's
/// name keeps its BDMV/STREAM folders, so the player finds BDMV/CLIPINF beside it; any other file
/// is its base name, as before. Each segment is encoded as `Uri.encode` does.
pub fn stream(endpoint: &str, id: &str, path: &str) -> String {
    let prefix = format!("/stream/{id}/");
    let name = path.strip_prefix(&prefix).unwrap_or(path);
    let encoded: Vec<String> = name.split('/').map(encode_segment).collect();
    format!("{endpoint}/stream/{id}/{}", encoded.join("/"))
}

fn encode_segment(segment: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        let c = byte as char;
        if byte < 0x80 && (c.is_ascii_alphanumeric() || "_-!.~'()*".contains(c)) {
            out.push(c);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 15) as usize] as char);
        }
    }
    out
}

pub fn clear() {
    ports().clear();
}

fn matches(pattern: &Regex, url: &str) -> bool {
    let Some(port) = pattern
        .captures(url)
        .and_then(|captures| captures.get(1))
        .and_then(|port| port.as_str().parse::<u32>().ok())
    else {
        return false;
    };
    u16::try_from(port).is_ok_and(|port| ports().contains(&port))
}

#[cfg(test)]
mod tests {
    use super::*;

    // `UsenetEngineUrlsTest`.
    #[test]
    fn only_urls_on_a_port_the_engine_served_count() {
        let id = "a".repeat(48);
        remember(40123);
        assert!(is_session(&format!(
            "http://127.0.0.1:40123/stream/{id}/movie.mkv"
        )));
        assert!(is_subtitle(&format!(
            "http://127.0.0.1:40123/subtitle/{id}/0/en.srt"
        )));
        assert!(!is_session(&format!(
            "http://127.0.0.1:40124/stream/{id}/movie.mkv"
        )));
        assert!(!is_session(&format!(
            "http://127.0.0.1:40123/stream/{}/movie.mkv",
            "A".repeat(48)
        )));
        assert!(!is_session(&format!(
            "http://localhost:40123/stream/{id}/movie.mkv"
        )));
        for port in 50000..50008 {
            remember(port);
        }
        assert!(!is_session(&format!(
            "http://127.0.0.1:40123/stream/{id}/movie.mkv"
        )));
    }

    #[test]
    fn stream_urls_encode_each_segment_and_keep_disc_folders() {
        let id = "b".repeat(48);
        assert_eq!(
            stream(
                "http://127.0.0.1:1",
                &id,
                &format!("/stream/{id}/BDMV/STREAM/00001.m2ts")
            ),
            format!("http://127.0.0.1:1/stream/{id}/BDMV/STREAM/00001.m2ts")
        );
        assert_eq!(
            stream(
                "http://127.0.0.1:1",
                &id,
                &format!("/stream/{id}/A movie [x]+é.mkv")
            ),
            format!("http://127.0.0.1:1/stream/{id}/A%20movie%20%5Bx%5D%2B%C3%A9.mkv")
        );
    }
}
