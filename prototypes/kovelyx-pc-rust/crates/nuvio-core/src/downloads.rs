//! Offline download models and pure helpers (`DownloadsModels.kt`, `DownloadsRepository.kt`).
//!
//! Desktop-relevant subset: enqueue validation, file naming, header sanitizing, series sorting,
//! and the subtitle manifest codec. Network/file transfer lives in the desktop shell.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::streams::StreamSubtitle;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DownloadStatus {
    #[default]
    Downloading,
    Paused,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubtitleAddonRequest {
    pub url: String,
    pub addon_id: String,
    pub addon_name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DownloadTorrentSource {
    pub info_hash: String,
    pub file_idx: Option<i32>,
    pub filename: Option<String>,
    pub trackers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DownloadItem {
    pub id: String,
    pub content_type: String,
    pub parent_meta_id: String,
    pub parent_meta_type: String,
    pub video_id: String,
    pub title: String,
    pub logo: Option<String>,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub season_number: Option<i32>,
    pub episode_number: Option<i32>,
    pub episode_title: Option<String>,
    pub episode_thumbnail: Option<String>,
    pub stream_title: String,
    pub stream_subtitle: Option<String>,
    pub provider_name: String,
    pub provider_addon_id: Option<String>,
    pub source_url: String,
    pub source_headers: BTreeMap<String, String>,
    pub source_response_headers: BTreeMap<String, String>,
    pub torrent_source: Option<DownloadTorrentSource>,
    pub subtitle_requests: Vec<SubtitleAddonRequest>,
    pub source_subtitles: Vec<StreamSubtitle>,
    pub local_file_uri: Option<String>,
    pub file_name: String,
    pub status: DownloadStatus,
    pub downloaded_bytes: i64,
    pub total_bytes: Option<i64>,
    pub error_message: Option<String>,
    pub created_at_epoch_ms: i64,
    pub updated_at_epoch_ms: i64,
}

impl Default for DownloadItem {
    fn default() -> Self {
        Self {
            id: String::new(),
            content_type: String::new(),
            parent_meta_id: String::new(),
            parent_meta_type: String::new(),
            video_id: String::new(),
            title: String::new(),
            logo: None,
            poster: None,
            background: None,
            season_number: None,
            episode_number: None,
            episode_title: None,
            episode_thumbnail: None,
            stream_title: String::new(),
            stream_subtitle: None,
            provider_name: String::new(),
            provider_addon_id: None,
            source_url: String::new(),
            source_headers: BTreeMap::new(),
            source_response_headers: BTreeMap::new(),
            torrent_source: None,
            subtitle_requests: Vec::new(),
            source_subtitles: Vec::new(),
            local_file_uri: None,
            file_name: String::new(),
            status: DownloadStatus::Downloading,
            downloaded_bytes: 0,
            total_bytes: None,
            error_message: None,
            created_at_epoch_ms: 0,
            updated_at_epoch_ms: 0,
        }
    }
}

/// The profile-scoped SQLite `downloads` setting shared by desktop shells.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredDownloadsPayload {
    pub items: Vec<DownloadItem>,
}

impl DownloadItem {
    pub fn is_episode(&self) -> bool {
        self.season_number.is_some() && self.episode_number.is_some()
    }

    pub fn is_playable(&self) -> bool {
        self.status == DownloadStatus::Completed
            && self
                .local_file_uri
                .as_deref()
                .is_some_and(|uri| !uri.trim().is_empty())
    }

    pub fn display_subtitle(&self) -> String {
        self.episode_title.clone().unwrap_or_default()
    }

    pub fn progress_fraction(&self) -> f32 {
        let total = self.total_bytes.filter(|total| *total > 0).unwrap_or(0);
        if total <= 0 {
            return 0.0;
        }
        (self.downloaded_bytes as f64 / total as f64).clamp(0.0, 1.0) as f32
    }

    pub fn logical_content_key(&self) -> String {
        build_logical_key(&self.parent_meta_id, self.season_number, self.episode_number)
    }

    pub fn size_on_disk_bytes(&self) -> i64 {
        if self.status == DownloadStatus::Completed {
            self.total_bytes.unwrap_or(self.downloaded_bytes)
        } else {
            self.downloaded_bytes
        }
    }

    pub fn has_known_size(&self) -> bool {
        self.total_bytes.unwrap_or(0) > 0
    }

    pub fn poster_artwork(&self) -> Option<String> {
        non_blank(&self.poster)
            .or_else(|| non_blank(&self.background))
            .or_else(|| non_blank(&self.episode_thumbnail))
    }

    pub fn landscape_artwork(&self) -> Option<String> {
        non_blank(&self.episode_thumbnail)
            .or_else(|| non_blank(&self.background))
            .or_else(|| non_blank(&self.poster))
    }

    pub fn has_playable_local_file(&self) -> bool {
        self.status == DownloadStatus::Completed
    }
}

fn non_blank(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DownloadTorrentStats {
    pub connected_peers: u32,
    pub connected_seeds: u32,
    pub download_rate_bytes_per_second: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DownloadsUiState {
    pub items: Vec<DownloadItem>,
    pub torrent_stats: BTreeMap<String, DownloadTorrentStats>,
    pub queued_torrent_ids: Vec<String>,
}

impl DownloadsUiState {
    pub fn active_items(&self) -> Vec<&DownloadItem> {
        self.items
            .iter()
            .filter(|item| item.status != DownloadStatus::Completed)
            .collect()
    }

    pub fn completed_items(&self) -> Vec<&DownloadItem> {
        self.items
            .iter()
            .filter(|item| item.status == DownloadStatus::Completed)
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DownloadEnqueueResult {
    Started,
    Replaced,
    MissingUrl,
    UnsupportedFormat,
    P2pDisabled,
}

impl DownloadEnqueueResult {
    /// Localized toast key (`DownloadEnqueueResult.toastMessage()`).
    pub fn toast_key(self) -> &'static str {
        match self {
            Self::Started => "downloads_enqueue_started",
            Self::Replaced => "downloads_enqueue_replaced",
            Self::MissingUrl => "downloads_enqueue_missing_url",
            Self::UnsupportedFormat => "downloads_enqueue_unsupported_format",
            Self::P2pDisabled => "downloads_enqueue_p2p_disabled",
        }
    }
}

/// `sortedForSeriesDownloads`: season, episode, episode title, title, id.
pub fn sorted_for_series_downloads(items: &mut [DownloadItem]) {
    items.sort_by(|a, b| {
        let season_a = a.season_number.unwrap_or(i32::MAX);
        let season_b = b.season_number.unwrap_or(i32::MAX);
        season_a
            .cmp(&season_b)
            .then_with(|| {
                let episode_a = a.episode_number.unwrap_or(i32::MAX);
                let episode_b = b.episode_number.unwrap_or(i32::MAX);
                episode_a.cmp(&episode_b)
            })
            .then_with(|| {
                let title_a = a
                    .episode_title
                    .as_deref()
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase();
                let title_b = b
                    .episode_title
                    .as_deref()
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase();
                title_a.cmp(&title_b)
            })
            .then_with(|| a.title.trim().to_lowercase().cmp(&b.title.trim().to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// `buildLogicalKey`.
pub fn build_logical_key(
    parent_meta_id: &str,
    season_number: Option<i32>,
    episode_number: Option<i32>,
) -> String {
    if let (Some(season), Some(episode)) = (season_number, episode_number) {
        format!("{}|{season}|{episode}", parent_meta_id.trim())
    } else {
        format!("{}|movie", parent_meta_id.trim())
    }
}

/// `sanitizeRequestHeaders`: drops blank entries and Accept-Encoding / Range.
pub fn sanitize_request_headers(headers: Option<&BTreeMap<String, String>>) -> BTreeMap<String, String> {
    headers
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| {
            let key = key.trim();
            let value = value.trim();
            if key.is_empty()
                || value.is_empty()
                || key.eq_ignore_ascii_case("accept-encoding")
                || key.eq_ignore_ascii_case("range")
            {
                None
            } else {
                Some((key.to_owned(), value.to_owned()))
            }
        })
        .collect()
}

/// `sanitizeResponseHeaders`: trims keys/values and drops blanks.
pub fn sanitize_response_headers(headers: Option<&BTreeMap<String, String>>) -> BTreeMap<String, String> {
    headers
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| {
            let key = key.trim();
            let value = value.trim();
            (!key.is_empty() && !value.is_empty()).then(|| (key.to_owned(), value.to_owned()))
        })
        .collect()
}

/// `String.sanitizeFileName`: `[^A-Za-z0-9._ -]` -> `_`.
pub fn sanitize_file_name(value: &str) -> String {
    value
        .trim()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | ' ' | '-') {
                character
            } else {
                '_'
            }
        })
        .collect()
}

/// Owned variant of `fileExtensionFromUrl` for filenames.
pub fn extension_from_url(url: &str) -> Option<String> {
    let without_query = url.split(['?', '#']).next().unwrap_or("");
    let suffix = without_query
        .rsplit_once('.')
        .map(|(_, suffix)| suffix.trim().to_lowercase())
        .unwrap_or_default();
    (2..=5)
        .contains(&suffix.len())
        .then_some(suffix)
        .filter(|value| value.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// `buildFileName`: sanitized base (max 92 chars) + `_downloadId.extension`.
#[allow(clippy::too_many_arguments)]
pub fn build_file_name(
    title: &str,
    season_number: Option<i32>,
    episode_number: Option<i32>,
    episode_title: Option<&str>,
    fallback_title: &str,
    source_url: &str,
    source_file_name: Option<&str>,
    download_id: &str,
) -> String {
    let base_title = if let (Some(season), Some(episode)) = (season_number, episode_number) {
        let mut value = format!("{title} S{season:02}E{episode:02}");
        if let Some(episode_title) = episode_title.filter(|value| !value.trim().is_empty()) {
            value.push(' ');
            value.push_str(episode_title);
        }
        value
    } else if title.trim().is_empty() {
        fallback_title.to_owned()
    } else {
        title.to_owned()
    };
    let sanitized = sanitize_file_name(&base_title);
    let sanitized = if sanitized.is_empty() {
        "download".to_owned()
    } else {
        sanitized.chars().take(92).collect::<String>()
    };
    let extension = extension_from_url(source_url)
        .or_else(|| source_file_name.and_then(extension_from_url))
        .unwrap_or_else(|| "mp4".into());
    format!("{sanitized}_{download_id}.{extension}")
}

/// `String.isSupportedDownloadUrl`: http(s) progressive URLs only.
pub fn is_supported_download_url(url: &str) -> bool {
    let normalized = url.trim().to_ascii_lowercase();
    if !(normalized.starts_with("http://") || normalized.starts_with("https://")) {
        return false;
    }
    if normalized.starts_with("magnet:") {
        return false;
    }
    if normalized.ends_with(".m3u8") || normalized.contains(".m3u8?") {
        return false;
    }
    if normalized.ends_with(".mpd") || normalized.contains(".mpd?") {
        return false;
    }
    if normalized.ends_with(".torrent") || normalized.contains(".torrent?") {
        return false;
    }
    true
}

/// Enqueue validation (URL required, ClearKey and unsupported formats rejected).
pub fn validate_download_stream(
    source_url: Option<&str>,
    clear_keys: Option<&str>,
) -> Result<String, DownloadEnqueueResult> {
    let Some(source_url) = source_url.map(str::trim).filter(|url| !url.is_empty()) else {
        return Err(DownloadEnqueueResult::MissingUrl);
    };
    if clear_keys.is_some() {
        return Err(DownloadEnqueueResult::UnsupportedFormat);
    }
    if !is_supported_download_url(source_url) {
        return Err(DownloadEnqueueResult::UnsupportedFormat);
    }
    Ok(source_url.to_owned())
}

pub fn next_download_id(now_epoch_ms: i64, ordinal: u64) -> String {
    format!("{}_{}", to_base36(now_epoch_ms.max(0) as u64), to_base36(ordinal))
}

fn to_base36(mut value: u64) -> String {
    if value == 0 {
        return "0".into();
    }
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut result = Vec::new();
    while value > 0 {
        result.push(DIGITS[(value % 36) as usize] as char);
        value /= 36;
    }
    result.iter().rev().collect()
}

/// `SubtitleManifest` JSON payload (`DownloadSubtitles.kt`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DownloadSubtitleManifest {
    pub complete: bool,
    pub tracks: Vec<DownloadedSubtitle>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DownloadedSubtitle {
    pub source_url: String,
    pub file_name: String,
    pub language: String,
    pub name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::streams::StreamSubtitle;

    fn item(id: &str, season: Option<i32>, episode: Option<i32>) -> DownloadItem {
        DownloadItem {
            id: id.into(),
            title: "Synthetic Show".into(),
            episode_title: Some("Pilot".into()),
            season_number: season,
            episode_number: episode,
            status: DownloadStatus::Completed,
            ..DownloadItem::default()
        }
    }

    #[test]
    fn filename_extension_fallback_uses_url_then_source_name_then_mp4() {
        assert_eq!(
            build_file_name(
                "Movie",
                None,
                None,
                None,
                "",
                "https://x/video",
                Some("original.mkv"),
                "d1"
            ),
            "Movie_d1.mkv"
        );
        assert_eq!(
            build_file_name(
                "Movie",
                None,
                None,
                None,
                "",
                "https://x/video",
                Some("original.unknownext"),
                "d1"
            ),
            "Movie_d1.mp4"
        );
        assert_eq!(
            build_file_name("Movie", None, None, None, "", "https://x/video.mp4", None, "d1"),
            "Movie_d1.mp4"
        );
    }

    #[test]
    fn logical_keys_and_series_sorting_match_upstream() {
        assert_eq!(build_logical_key(" tt1 ", Some(2), Some(3)), "tt1|2|3");
        assert_eq!(build_logical_key(" tt1 ", None, None), "tt1|movie");
        let mut items = vec![
            item("z", Some(2), Some(2)),
            item("a", Some(1), Some(2)),
            item("b", Some(1), Some(1)),
            item("m", None, None),
        ];
        sorted_for_series_downloads(&mut items);
        assert_eq!(
            items.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
            vec!["b", "a", "z", "m"]
        );
    }

    #[test]
    fn file_names_follow_upstream_rules() {
        assert_eq!(
            build_file_name(
                "Movie: Test",
                None,
                None,
                None,
                "Fallback",
                "https://cdn.invalid/a.mkv?token=1",
                None,
                "id1"
            ),
            "Movie_ Test_id1.mkv"
        );
        assert_eq!(
            build_file_name(
                "Show",
                Some(1),
                Some(2),
                Some("Pilot"),
                "Fallback",
                "https://cdn.invalid/video",
                None,
                "id2"
            ),
            "Show S01E02 Pilot_id2.mp4"
        );
        assert_eq!(
            extension_from_url("https://x/a.M3U8?q=1").as_deref(),
            Some("m3u8")
        );
        assert_eq!(
            extension_from_url("https://x/a.webm#t=1").as_deref(),
            Some("webm")
        );
        assert_eq!(sanitize_file_name(" a/b:c "), "a_b_c");
    }

    #[test]
    fn urls_headers_and_clearkey_validation_match_upstream() {
        assert!(is_supported_download_url("https://cdn.invalid/video.mkv"));
        assert!(!is_supported_download_url("magnet:?xt=urn:btih:x"));
        assert!(!is_supported_download_url("https://cdn.invalid/live.m3u8?x=1"));
        assert!(!is_supported_download_url("https://cdn.invalid/video.mpd"));
        assert!(!is_supported_download_url("https://cdn.invalid/video.torrent?x"));
        assert_eq!(
            validate_download_stream(Some(" "), None),
            Err(DownloadEnqueueResult::MissingUrl)
        );
        assert_eq!(
            validate_download_stream(
                Some("https://cdn.invalid/video.mkv"),
                Some("00112233445566778899aabbccddeeff:ffeeddccbbaa99887766554433221100")
            ),
            Err(DownloadEnqueueResult::UnsupportedFormat)
        );
        let headers = BTreeMap::from([
            ("Accept-Encoding".into(), "gzip".into()),
            (" range ".into(), "bytes=0-".into()),
            ("Referer".into(), " https://site.invalid ".into()),
            ("Blank".into(), " ".into()),
        ]);
        assert_eq!(
            sanitize_request_headers(Some(&headers)),
            BTreeMap::from([("Referer".to_string(), "https://site.invalid".to_string())])
        );
        assert_eq!(
            sanitize_response_headers(Some(&headers)),
            BTreeMap::from([
                ("Accept-Encoding".to_string(), "gzip".to_string()),
                ("range".to_string(), "bytes=0-".to_string()),
                ("Referer".to_string(), "https://site.invalid".to_string()),
            ])
        );
    }

    #[test]
    fn download_id_and_manifest_roundtrip() {
        assert_eq!(next_download_id(0, 1), "0_1");
        assert_eq!(next_download_id(36, 36), "10_10");
        let manifest = DownloadSubtitleManifest {
            complete: true,
            tracks: vec![DownloadedSubtitle {
                source_url: "https://sub.invalid/en.srt".into(),
                file_name: "0.srt".into(),
                language: "en".into(),
                name: Some("English".into()),
            }],
        };
        let payload = serde_json::to_string(&manifest).unwrap();
        assert!(payload.contains("\"sourceUrl\""));
        assert_eq!(
            serde_json::from_str::<DownloadSubtitleManifest>(&payload).unwrap(),
            manifest
        );
        let stream_subtitle = StreamSubtitle {
            url: "https://sub.invalid/en.srt".into(),
            language: "en".into(),
            name: Some("English".into()),
            headers: Some(BTreeMap::from([("Authorization".into(), "Bearer x".into())])),
        };
        let encoded = serde_json::to_string(&stream_subtitle).unwrap();
        assert!(encoded.contains("headers") || encoded.contains("\"headers\":"));
    }

    #[test]
    fn download_torrent_source_defaults_and_toast_key() {
        let item = DownloadItem::default();
        assert!(item.torrent_source.is_none());
        assert_eq!(
            DownloadEnqueueResult::P2pDisabled.toast_key(),
            "downloads_enqueue_p2p_disabled"
        );
        let source = DownloadTorrentSource {
            info_hash: "abc".into(),
            file_idx: Some(1),
            filename: Some("video.mkv".into()),
            trackers: vec!["udp://t".into()],
        };
        let json = serde_json::to_value(&source).unwrap();
        assert_eq!(json["infoHash"], "abc");
        assert_eq!(json["fileIdx"], 1);
        assert_eq!(json["filename"], "video.mkv");
    }
}
