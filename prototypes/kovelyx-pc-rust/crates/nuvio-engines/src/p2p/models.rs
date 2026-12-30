//! P2P torrent streaming models, settings, and magnet URI builder.
//!
//! Mirrors `P2pStreaming.kt` in `NuvioDesktop`.

use serde::{Deserialize, Serialize};

/// `P2pStreamingEngine.DEFAULT_TRACKERS` (`P2pStreamingEngine.desktop.kt`).
pub const DEFAULT_P2P_TRACKERS: &[&str] = &[
    "udp://zer0day.ch:1337/announce",
    "udp://tracker.publictracker.xyz:6969/announce",
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.demonii.com:1337/announce",
    "udp://open.stealth.si:80/announce",
    "http://tracker.renfei.net:8080/announce",
    "udp://udp.tracker.projectk.org:23333/announce",
    "udp://tracker.tryhackx.org:6969/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://tracker.theoks.net:6969/announce",
    "udp://tracker.startwork.cv:1337/announce",
    "udp://tracker.qu.ax:6969/announce",
    "udp://tracker.plx.im:6969/announce",
    "udp://tracker.nyaa.vc:6969/announce",
    "udp://tracker.iperson.xyz:6969/announce",
    "udp://tracker.gmi.gd:6969/announce",
    "udp://tracker.fnix.net:6969/announce",
    "udp://tracker.flatuslifir.is:6969/announce",
    "udp://tracker.ducks.party:1984/announce",
    "udp://tracker.bluefrog.pw:2710/announce",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum P2pTorrentProfile {
    Soft,
    #[default]
    Balanced,
    Fast,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum P2pCacheSize {
    MemoryOnly,
    None,
    #[default]
    Gb2,
    Gb5,
    Gb10,
}

impl P2pCacheSize {
    pub fn bytes(self) -> u64 {
        const GIB: u64 = 1024 * 1024 * 1024;
        match self {
            Self::MemoryOnly | Self::None => 0,
            Self::Gb2 => 2 * GIB,
            Self::Gb5 => 5 * GIB,
            Self::Gb10 => 10 * GIB,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct P2pSettings {
    #[serde(default)]
    pub p2p_enabled: bool,
    #[serde(default = "default_true")]
    pub enable_upload: bool,
    #[serde(default)]
    pub hide_torrent_stats: bool,
    #[serde(default)]
    pub torrent_profile: P2pTorrentProfile,
    #[serde(default)]
    pub cache_size: P2pCacheSize,
}

fn default_true() -> bool {
    true
}

impl Default for P2pSettings {
    fn default() -> Self {
        Self {
            p2p_enabled: false,
            enable_upload: true,
            hide_torrent_stats: false,
            torrent_profile: P2pTorrentProfile::Balanced,
            cache_size: P2pCacheSize::Gb2,
        }
    }
}

impl P2pSettings {
    /// Read the established profile-scoped keys, preserving old aliases and defaults used by
    /// both desktop frontends. The caller supplies its authorized profile preference reader.
    pub fn from_storage(read: impl Fn(&str) -> Option<String>) -> Self {
        let read = |key| {
            read(key).or_else(|| {
                let legacy = match key {
                    "enable_upload" => "p2p_enable_upload",
                    "hide_torrent_stats" => "p2p_hide_torrent_stats",
                    "torrent_profile" => "p2p_torrent_profile",
                    "cache_size" => "p2p_cache_size",
                    _ => return None,
                };
                read(legacy)
            })
        };
        let flag = |key| read(key).map(|v| v.trim().eq_ignore_ascii_case("true"));
        let defaults = Self::default();
        Self {
            p2p_enabled: flag("p2p_enabled").unwrap_or(defaults.p2p_enabled),
            enable_upload: flag("enable_upload").unwrap_or(defaults.enable_upload),
            hide_torrent_stats: flag("hide_torrent_stats").unwrap_or(defaults.hide_torrent_stats),
            torrent_profile: match read("torrent_profile").as_deref().map(str::trim) {
                Some("SOFT") => P2pTorrentProfile::Soft,
                Some("FAST") => P2pTorrentProfile::Fast,
                _ => P2pTorrentProfile::Balanced,
            },
            cache_size: match read("cache_size").as_deref().map(str::trim) {
                Some("MEMORY_ONLY") => P2pCacheSize::MemoryOnly,
                Some("NONE") => P2pCacheSize::None,
                Some("GB_5") => P2pCacheSize::Gb5,
                Some("GB_10") => P2pCacheSize::Gb10,
                _ => P2pCacheSize::Gb2,
            },
        }
    }
}

/// Accept only a capability URL emitted by the supported P2P engine. The lease that owns this
/// URL is held by the native decoder; never send it to addons, logs, clipboard or Watch Party.
pub fn is_loopback_playback_route(url: &str) -> bool {
    let Some((port, token)) = url
        .strip_prefix("http://127.0.0.1:")
        .and_then(|s| s.split_once("/stream/"))
    else {
        return false;
    };
    !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|p| p != 0)
        && token.len() == 64
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct P2pCacheState {
    pub used_bytes: u64,
    pub protected_bytes: u64,
    pub is_clearing: bool,
    pub has_measurement: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct P2pCacheClearResult {
    pub reclaimed_bytes: u64,
    pub remaining_bytes: u64,
    pub protected_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct P2pStreamRequest {
    pub info_hash: String,
    pub file_idx: Option<u32>,
    pub filename: Option<String>,
    #[serde(default)]
    pub trackers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum P2pStreamingState {
    Idle,
    Connecting {
        phase: String,
        download_speed: u64,
        upload_speed: u64,
        peers: u32,
        seeds: u32,
    },
    Streaming {
        local_url: String,
        download_speed: u64,
        upload_speed: u64,
        peers: u32,
        seeds: u32,
        buffer_progress: f32,
        total_progress: f32,
        downloaded_bytes: u64,
        verified_bytes: u64,
        delivered_bytes: u64,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum P2pError {
    #[error("P2P engine library unavailable: {0}")]
    LibraryUnavailable(String),
    #[error("P2P engine ABI mismatch: expected API version 3, got {0}")]
    AbiMismatch(u32),
    #[error("P2P engine error ({code}): {message}")]
    Engine { code: u32, message: String },
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("P2P stream start was cancelled")]
    Cancelled,
}

/// `canonicalP2pInfoHash`: 40 or 64 hexadecimal characters, lowercased.
pub fn canonical_p2p_info_hash(info_hash: &str) -> Result<String, P2pError> {
    let canonical = info_hash.trim().to_lowercase();
    if (canonical.len() == 40 || canonical.len() == 64)
        && canonical
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    {
        Ok(canonical)
    } else {
        Err(P2pError::InvalidArgument(
            "Torrent info hash must be 40 or 64 hexadecimal characters".into(),
        ))
    }
}

/// `buildP2pMagnetUri`: `btih` for v1 hashes, `btmh:1220` for v2, then each non-blank distinct
/// tracker percent-encoded over the RFC 3986 unreserved set.
pub fn build_p2p_magnet_uri(info_hash: &str, trackers: &[String]) -> Result<String, P2pError> {
    let canonical = canonical_p2p_info_hash(info_hash)?;
    let topic = if canonical.len() == 40 {
        format!("urn:btih:{canonical}")
    } else {
        format!("urn:btmh:1220{canonical}")
    };
    let mut out = format!("magnet:?xt={topic}");
    let mut seen: Vec<&str> = Vec::new();
    for tracker in trackers
        .iter()
        .map(String::as_str)
        .filter(|t| !t.trim().is_empty())
    {
        if seen.contains(&tracker) {
            continue;
        }
        seen.push(tracker);
        out.push_str("&tr=");
        out.push_str(&encode_p2p_query_value(tracker));
    }
    Ok(out)
}

/// `encodeP2pQueryValue`.
fn encode_p2p_query_value(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    out
}

/// `formatP2pSpeed`.
pub fn format_p2p_speed(bytes_per_sec: u64) -> String {
    if bytes_per_sec >= 1_048_576 {
        format!("{} MB/s", format_one_decimal(bytes_per_sec as f64 / 1_048_576.0))
    } else if bytes_per_sec >= 1_024 {
        format!("{} KB/s", (bytes_per_sec as f64 / 1_024.0).round() as i64)
    } else {
        format!("{bytes_per_sec} B/s")
    }
}

/// `formatP2pMegabytes`.
pub fn format_p2p_megabytes(bytes: u64) -> String {
    format!("{} MB", format_one_decimal(bytes as f64 / 1_048_576.0))
}

/// `Double.formatOneDecimal`.
fn format_one_decimal(value: f64) -> String {
    let rounded = (value * 10.0).round() / 10.0;
    let whole = rounded.trunc() as i64;
    let fraction = ((rounded - whole as f64) * 10.0) as i64;
    format!("{whole}.{fraction}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_magnets_like_upstream() {
        let hash = "ABCDEF0123456789ABCDEF0123456789ABCDEF01";
        let uri = build_p2p_magnet_uri(
            hash,
            &[
                "udp://a.b:1/announce".into(),
                " ".into(),
                "udp://a.b:1/announce".into(),
            ],
        )
        .unwrap();
        assert_eq!(
            uri,
            "magnet:?xt=urn:btih:abcdef0123456789abcdef0123456789abcdef01&tr=udp%3A%2F%2Fa.b%3A1%2Fannounce"
        );
        let v2 = "a".repeat(64);
        assert!(
            build_p2p_magnet_uri(&v2, &[])
                .unwrap()
                .starts_with("magnet:?xt=urn:btmh:1220aaaa")
        );
        assert!(build_p2p_magnet_uri("abc", &[]).is_err());
    }

    #[test]
    fn formats_speeds_and_sizes_like_upstream() {
        assert_eq!(format_p2p_speed(512), "512 B/s");
        assert_eq!(format_p2p_speed(2_048), "2 KB/s");
        assert_eq!(format_p2p_speed(3 * 1_048_576 / 2), "1.5 MB/s");
        assert_eq!(format_p2p_megabytes(1_048_576 * 10), "10.0 MB");
    }

    #[test]
    fn cache_size_bytes_match_upstream() {
        assert_eq!(P2pCacheSize::MemoryOnly.bytes(), 0);
        assert_eq!(P2pCacheSize::None.bytes(), 0);
        assert_eq!(P2pCacheSize::Gb2.bytes(), 2 * 1024 * 1024 * 1024);
        assert_eq!(P2pCacheSize::Gb5.bytes(), 5 * 1024 * 1024 * 1024);
        assert_eq!(P2pCacheSize::Gb10.bytes(), 10 * 1024 * 1024 * 1024);
    }
}
