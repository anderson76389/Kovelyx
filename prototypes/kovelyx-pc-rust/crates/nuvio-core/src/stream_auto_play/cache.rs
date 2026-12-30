//! `StreamLinkCacheRepository` (Reuse Last Link) and `BingeGroupCacheRepository`.
//!
//! Desktop keeps both in profile-scoped stores (`nuvio_stream_link_cache`,
//! `nuvio_binge_group_cache`); the port keeps their hashed keys in the profile settings table,
//! where the `stream_link_` / `binge_group_` prefixes keep them apart. Callers read and write
//! the store; this module builds keys and entries and checks their age.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// `CachedStreamLink` (the Usenet fields are kept for format parity; desktop has no Usenet).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CachedStreamLink {
    pub url: String,
    pub stream_name: String,
    pub addon_name: String,
    pub addon_id: String,
    pub cached_at_ms: i64,
    pub request_headers: BTreeMap<String, String>,
    pub response_headers: BTreeMap<String, String>,
    pub filename: Option<String>,
    pub video_hash: Option<String>,
    pub video_size: Option<i64>,
    pub info_hash: Option<String>,
    pub file_idx: Option<i32>,
    pub sources: Vec<String>,
    pub binge_group: Option<String>,
    pub stream_type: Option<String>,
    pub content_language: Option<String>,
    pub addon_logo: Option<String>,
    pub stream_description: Option<String>,
    pub clear_keys: Option<String>,
    pub nzb_url: Option<String>,
    pub release_title: Option<String>,
    pub published_at: Option<i64>,
    pub usenet_season: Option<i32>,
    pub usenet_episode: Option<i32>,
}

impl CachedStreamLink {
    /// `sanitizePlaybackHeaders` / `sanitizePlaybackResponseHeaders` on the stored headers
    /// (`StreamDestination.kt:428-429, 650-651, 899-900`).
    pub fn sanitize_headers(&mut self) {
        self.request_headers = crate::streams::sanitize_playback_headers(&self.request_headers)
            .into_iter()
            .collect();
        self.response_headers = crate::streams::sanitize_playback_response_headers(&self.response_headers)
            .into_iter()
            .collect();
    }

    /// The entry as stored, with its headers sanitized.
    pub fn to_storage_json(&self) -> serde_json::Result<String> {
        let mut entry = self.clone();
        entry.sanitize_headers();
        serde_json::to_string(&entry)
    }
}

/// `StreamLinkCacheRepository.contentKey`.
pub fn content_key(
    kind: &str,
    video_id: &str,
    parent_meta_id: Option<&str>,
    season: Option<i32>,
    episode: Option<i32>,
) -> String {
    let kind = kind.to_lowercase();
    match (parent_meta_id.filter(|id| !id.trim().is_empty()), season, episode) {
        (Some(parent), Some(season), Some(episode)) => {
            format!("{kind}|{}|s{season}|e{episode}|{video_id}", parent.trim())
        }
        _ => format!("{kind}|{video_id}"),
    }
}

/// `contentKey.fold(0L) { acc, c -> acc * 31 + c.code }.toULong()` (UTF-16 units, wrapping).
fn kotlin_hash(value: &str) -> u64 {
    value.encode_utf16().fold(0i64, |acc, unit| {
        acc.wrapping_mul(31).wrapping_add(i64::from(unit))
    }) as u64
}

/// `StreamLinkCacheRepository.hashedKey`.
pub fn stream_link_key(content_key: &str) -> String {
    format!("stream_link_{}", kotlin_hash(content_key))
}

/// `getValid`: the entry when it parses, is younger than `max_age_ms` and still names a URL,
/// torrent or NZB. `None` means the stored entry must be removed.
pub fn valid_entry(raw: &str, max_age_ms: i64, now_ms: i64) -> Option<CachedStreamLink> {
    let mut entry: CachedStreamLink = serde_json::from_str(raw).ok()?;
    let age = now_ms - entry.cached_at_ms;
    if entry.cached_at_ms <= 0 || age > max_age_ms {
        return None;
    }
    let blank = |value: &Option<String>| value.as_deref().is_none_or(|value| value.trim().is_empty());
    if entry.url.trim().is_empty() && blank(&entry.info_hash) && blank(&entry.nzb_url) {
        return None;
    }
    entry.sanitize_headers();
    Some(entry)
}

/// `BingeGroupCacheRepository` keys: the group, its file name and its info hash.
pub fn binge_group_keys(content_id: &str) -> [String; 3] {
    let hash = kotlin_hash(content_id);
    [
        format!("binge_group_{hash}"),
        format!("binge_group_fn_{hash}"),
        format!("binge_group_ih_{hash}"),
    ]
}

/// A remembered binge group (`get`, `getFilename`, `getInfoHash`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedBingeGroup {
    pub binge_group: String,
    pub filename: Option<String>,
    pub info_hash: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    // STR-15: stored and reopened entries carry sanitized headers.
    #[test]
    fn stored_and_reused_links_have_sanitized_headers() {
        let entry = CachedStreamLink {
            url: "http://127.0.0.1:9/video.mkv".into(),
            cached_at_ms: 1_000,
            request_headers: BTreeMap::from([
                ("Range".into(), "bytes=0-".into()),
                ("User-Agent".into(), " Test ".into()),
                ("X-Blank".into(), " ".into()),
            ]),
            response_headers: BTreeMap::from([
                ("Content-Range".into(), "bytes 0-1/2".into()),
                ("X-Empty".into(), String::new()),
            ]),
            ..Default::default()
        };
        let stored: CachedStreamLink = serde_json::from_str(&entry.to_storage_json().unwrap()).unwrap();
        assert_eq!(
            stored.request_headers,
            BTreeMap::from([("User-Agent".into(), "Test".into())])
        );
        assert_eq!(
            stored.response_headers,
            BTreeMap::from([("Content-Range".into(), "bytes 0-1/2".into())])
        );
        let raw = serde_json::to_string(&entry).unwrap();
        let reused = valid_entry(&raw, 10_000, 2_000).unwrap();
        assert_eq!(reused.request_headers, stored.request_headers);
        assert_eq!(reused.response_headers, stored.response_headers);
    }

    #[test]
    fn movie_cache_key_keeps_legacy_type_and_video_id_shape() {
        assert_eq!(content_key("movie", "tt123", None, None, None), "movie|tt123");
    }

    #[test]
    fn episode_cache_key_is_scoped_to_parent_show_and_episode() {
        let first = content_key("series", "video-id", Some("tt999"), Some(1), Some(1));
        let second = content_key("series", "video-id", Some("tt999"), Some(1), Some(2));
        assert_ne!(first, second);
        assert_eq!(first, "series|tt999|s1|e1|video-id");
    }

    #[test]
    fn hashed_keys_match_the_kotlin_fold() {
        // "ab" = 97 * 31 + 98.
        assert_eq!(stream_link_key("ab"), "stream_link_3105");
        // Negative Long values read as unsigned, as `toULong()` does.
        let long = "series|tt0000000|s1|e1|tt0000000:1:1";
        let signed = long.encode_utf16().fold(0i64, |acc, unit| {
            acc.wrapping_mul(31).wrapping_add(i64::from(unit))
        });
        assert_eq!(stream_link_key(long), format!("stream_link_{}", signed as u64));
        assert_eq!(binge_group_keys("ab")[1], "binge_group_fn_3105");
    }

    #[test]
    fn expired_or_empty_entries_are_dropped() {
        let entry = CachedStreamLink {
            url: "https://x/a.mkv".into(),
            cached_at_ms: 1_000,
            clear_keys: Some("00112233445566778899aabbccddeeff:ffeeddccbbaa99887766554433221100".into()),
            ..Default::default()
        };
        let raw = serde_json::to_string(&entry).unwrap();
        assert!(valid_entry(&raw, 500, 1_400).is_some());
        assert_eq!(
            valid_entry(&raw, 500, 1_400).unwrap().clear_keys.as_deref(),
            entry.clear_keys.as_deref()
        );
        assert!(valid_entry(&raw, 500, 1_600).is_none());
        let empty = serde_json::to_string(&CachedStreamLink {
            cached_at_ms: 1_000,
            ..Default::default()
        })
        .unwrap();
        assert!(valid_entry(&empty, 500, 1_100).is_none());
        assert!(valid_entry("not json", 500, 1_100).is_none());
    }
}
