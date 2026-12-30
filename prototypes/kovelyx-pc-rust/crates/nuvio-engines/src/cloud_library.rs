//! Cloud library (`features/cloud` in `NuvioDesktop`): the Torbox and Premiumize provider APIs
//! that list the files already stored in a connected Debrid account and resolve a playable link
//! for them.

use std::collections::BTreeMap;

use nuvio_net::{DEFAULT_RAW_RESPONSE_MAX_BYTES, HttpClient, NetError, RawResponse};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::debrid::api::query_string;
use crate::debrid::models::DebridProviderCapability;
use crate::debrid::settings::DebridSettings;
use crate::debrid::{PREMIUMIZE_ID, TORBOX_ID};

const TORBOX_BASE: &str = "https://api.torbox.app";
const PREMIUMIZE_BASE: &str = "https://www.premiumize.me";
const CLOUD_LIST_RESPONSE_MAX_BYTES: usize = 16 * 1024 * 1024;

/// The shipping service endpoints, with an explicit literal-loopback constructor for isolated
/// contract tests. No account or provider response can choose where an API key is sent.
#[derive(Clone, Debug)]
pub struct CloudListingOrigins {
    torbox: String,
    premiumize: String,
}

impl Default for CloudListingOrigins {
    fn default() -> Self {
        Self {
            torbox: TORBOX_BASE.into(),
            premiumize: PREMIUMIZE_BASE.into(),
        }
    }
}

impl CloudListingOrigins {
    pub fn fixture_origin(&self) -> Option<url::Url> {
        (self.torbox == self.premiumize && self.torbox.starts_with("http://127.0.0.1:"))
            .then(|| url::Url::parse(&self.torbox).ok())
            .flatten()
    }

    pub fn literal_loopback(base: &str) -> Option<Self> {
        let url = url::Url::parse(base).ok()?;
        if url.scheme() != "http"
            || url.host_str() != Some("127.0.0.1")
            || url.port().is_none()
            || url.path() != "/"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return None;
        }
        let base = url.origin().ascii_serialization();
        Some(Self {
            torbox: base.clone(),
            premiumize: base,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CloudLibraryItemType {
    Torrent,
    Usenet,
    WebDownload,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudLibraryFile {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub mime_type: Option<String>,
    #[serde(default = "default_true")]
    pub playable: bool,
    #[serde(default)]
    pub playback_url: Option<String>,
}

fn default_true() -> bool {
    true
}

impl CloudLibraryFile {
    pub fn stable_key(&self) -> String {
        self.id.clone().unwrap_or_else(|| self.name.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudLibraryItem {
    pub provider_id: String,
    pub provider_name: String,
    pub id: String,
    #[serde(rename = "type")]
    pub kind: CloudLibraryItemType,
    pub name: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub progress_fraction: Option<f32>,
    #[serde(default)]
    pub files: Vec<CloudLibraryFile>,
}

impl CloudLibraryItem {
    pub fn stable_key(&self) -> String {
        format!("{}:{:?}:{}", self.provider_id, self.kind, self.id)
    }

    pub fn playable_files(&self) -> Vec<CloudLibraryFile> {
        self.files.iter().filter(|file| file.playable).cloned().collect()
    }

    pub fn playback_video_id(&self, file: &CloudLibraryFile) -> String {
        format!("{}:{}", self.stable_key(), file.stable_key())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudLibraryProviderState {
    pub provider_id: String,
    pub provider_name: String,
    #[serde(default)]
    pub is_loading: bool,
    #[serde(default)]
    pub error_message: Option<String>,
    #[serde(default)]
    pub items: Vec<CloudLibraryItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudLibraryUiState {
    pub is_loaded: bool,
    pub is_enabled: bool,
    pub is_refreshing: bool,
    pub providers: Vec<CloudLibraryProviderState>,
}

impl CloudLibraryUiState {
    pub fn disabled() -> Self {
        Self {
            is_loaded: true,
            is_enabled: false,
            is_refreshing: false,
            providers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CloudLibraryPlaybackResult {
    Success {
        url: String,
        #[serde(default)]
        filename: Option<String>,
        #[serde(default)]
        video_size_bytes: Option<u64>,
    },
    MissingCredentials,
    NotPlayable,
    Failed {
        #[serde(default)]
        message: Option<String>,
    },
}

// ---- HTTP helpers ---------------------------------------------------------------------------

fn auth_headers(api_key: &str) -> Vec<(String, String)> {
    let key = api_key.trim();
    vec![
        ("Authorization".into(), format!("Bearer {key}")),
        ("Accept".into(), "application/json".into()),
    ]
}

async fn send(
    http: &HttpClient,
    method: &str,
    url: &str,
    headers: &[(String, String)],
    max_bytes: usize,
) -> Result<RawResponse, String> {
    http.request_raw(method, url, headers, "", max_bytes)
        .await
        .map_err(|error: NetError| error.to_string())
}

fn scalar_string(value: Option<&Value>) -> Option<String> {
    let value = value?;
    let text = match value {
        Value::String(text) => text.trim().to_string(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}

// ---- Torbox ---------------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
struct TorboxEnvelope<T> {
    #[serde(default)]
    success: Option<bool>,
    #[serde(default)]
    data: Option<T>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    detail: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TorboxCloudItemDto {
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    hash: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    download_state: Option<String>,
    #[serde(default)]
    progress: Option<f64>,
    #[serde(default)]
    download_progress: Option<f64>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    total_size: Option<u64>,
    #[serde(default)]
    files: Option<Vec<TorboxCloudFileDto>>,
}

#[derive(Debug, Deserialize)]
struct TorboxCloudFileDto {
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    short_name: Option<String>,
    #[serde(default)]
    absolute_path: Option<String>,
    #[serde(default)]
    mimetype: Option<String>,
    #[serde(default)]
    mime_type: Option<String>,
    #[serde(default)]
    size: Option<u64>,
}

fn first_non_blank(values: &[Option<&str>]) -> Option<String> {
    values
        .iter()
        .flatten()
        .map(|value| value.trim())
        .find(|value| !value.is_empty())
        .map(str::to_string)
}

fn path_basename(value: &str) -> &str {
    value
        .rsplit('/')
        .next()
        .unwrap_or(value)
        .rsplit('\\')
        .next()
        .unwrap_or(value)
}

fn normalize_display_name(value: &str) -> String {
    let trimmed = value.trim();
    let without_slash = trimmed.rsplit('/').next().unwrap_or(trimmed);
    let without_backslash = without_slash.rsplit('\\').next().unwrap_or(without_slash);
    let without_extension = without_backslash
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(value);
    let lowercase = without_extension.to_lowercase();
    let mut normalized = String::new();
    let mut pending_space = false;
    for character in lowercase.chars() {
        if character.is_ascii_alphanumeric() {
            if pending_space && !normalized.is_empty() {
                normalized.push(' ');
            }
            pending_space = false;
            normalized.push(character);
        } else {
            pending_space = true;
        }
    }
    normalized.trim().to_string()
}

fn same_display_name(left: &str, right: Option<&str>) -> bool {
    let normalized = normalize_display_name(left);
    !normalized.is_empty() && Some(normalized.as_str()) == right.map(normalize_display_name).as_deref()
}

fn is_path_like(value: &str) -> bool {
    value.contains('/') || value.contains('\\')
}

fn is_usable_cloud_file_name(name: &str, parent_name: Option<&str>, path_name: Option<&str>) -> bool {
    if name.trim().is_empty() || same_display_name(name, parent_name) {
        return false;
    }
    if !name.contains('.') {
        let path_without_extension =
            path_name.map(|path| path.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(path));
        if same_display_name(name, path_without_extension) {
            return false;
        }
    }
    true
}

fn best_cloud_file_name(dto: &TorboxCloudFileDto, parent_name: Option<&str>) -> Option<String> {
    let raw_name = dto
        .name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let short = dto
        .short_name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let path_name = dto
        .absolute_path
        .as_deref()
        .map(str::trim)
        .map(path_basename)
        .filter(|value| !value.is_empty());
    let raw_name_basename = raw_name
        .filter(|value| is_path_like(value))
        .map(path_basename)
        .filter(|value| !value.is_empty());
    let raw_name_not_path = raw_name.filter(|value| !is_path_like(value));
    let absolute = dto
        .absolute_path
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let candidates = [
        short,
        raw_name_basename,
        raw_name_not_path,
        path_name,
        raw_name,
        absolute,
    ];
    candidates
        .iter()
        .flatten()
        .copied()
        .find(|candidate| is_usable_cloud_file_name(candidate, parent_name, path_name))
        .map(str::to_string)
        .or_else(|| first_non_blank(&candidates))
}

fn is_playable_cloud_file(name: &str, mime_type: Option<&str>) -> bool {
    if mime_type
        .map(|value| value.trim().to_ascii_lowercase())
        .is_some_and(|value| value.starts_with("video/"))
    {
        return true;
    }
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        extension.as_str(),
        "3g2"
            | "3gp"
            | "avi"
            | "divx"
            | "flv"
            | "m2ts"
            | "m4v"
            | "mkv"
            | "mov"
            | "mp4"
            | "mpeg"
            | "mpg"
            | "mts"
            | "ogm"
            | "ogv"
            | "ts"
            | "webm"
            | "wmv"
    )
}

fn torbox_cloud_file(dto: &TorboxCloudFileDto, parent_name: Option<&str>) -> Option<CloudLibraryFile> {
    let name = best_cloud_file_name(dto, parent_name)?;
    let file_id = scalar_string(dto.id.as_ref());
    let mime = first_non_blank(&[dto.mimetype.as_deref(), dto.mime_type.as_deref()]);
    let playable = file_id.is_some() && is_playable_cloud_file(&name, mime.as_deref());
    Some(CloudLibraryFile {
        id: file_id,
        name,
        size_bytes: dto.size,
        mime_type: mime,
        playable,
        playback_url: None,
    })
}

fn torbox_cloud_item(
    dto: TorboxCloudItemDto,
    provider_id: &str,
    provider_name: &str,
    kind: CloudLibraryItemType,
) -> Option<CloudLibraryItem> {
    let item_id = scalar_string(dto.id.as_ref()).or_else(|| {
        dto.hash
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    })?;
    let item_name = first_non_blank(&[dto.name.as_deref()]).unwrap_or_else(|| item_id.clone());
    let mapped_files: Vec<CloudLibraryFile> = dto
        .files
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter_map(|file| torbox_cloud_file(file, Some(&item_name)))
        .collect();
    let files_size = if mapped_files.is_empty() {
        None
    } else {
        let sizes: Vec<u64> = mapped_files.iter().filter_map(|file| file.size_bytes).collect();
        (!sizes.is_empty()).then(|| sizes.into_iter().fold(0, u64::saturating_add))
    };
    let progress = dto.progress.or(dto.download_progress).map(|value| {
        let normalized = if value > 1.0 { value / 100.0 } else { value };
        (normalized as f32).clamp(0.0, 1.0)
    });
    Some(CloudLibraryItem {
        provider_id: provider_id.to_string(),
        provider_name: provider_name.to_string(),
        id: item_id,
        kind,
        name: item_name,
        status: first_non_blank(&[
            dto.status.as_deref(),
            dto.download_state.as_deref(),
            dto.state.as_deref(),
        ]),
        size_bytes: dto.size.or(dto.total_size).or(files_size),
        progress_fraction: progress,
        files: mapped_files,
    })
}

fn torbox_error(response: &TorboxEnvelope<Value>, status: u16, raw: &str) -> String {
    if let Some(message) = response
        .detail
        .as_deref()
        .or(response.error.as_deref())
        .map(str::trim)
        .filter(|message| !message.is_empty())
    {
        return message.to_string();
    }
    if !raw.trim().is_empty() {
        return raw.to_string();
    }
    format!("Torbox request failed (HTTP {status}).")
}

async fn torbox_list_cloud_kind(
    http: &HttpClient,
    base: &str,
    api_key: &str,
    kind: &str,
) -> Result<Vec<TorboxCloudItemDto>, String> {
    let headers = auth_headers(api_key);
    let mut items = Vec::new();
    let mut offset = 0usize;
    let mut limit = 100usize;
    loop {
        let url = format!("{base}/v1/api/{kind}/mylist?offset={offset}&limit={limit}");
        let raw = send(http, "GET", &url, &headers, CLOUD_LIST_RESPONSE_MAX_BYTES).await?;
        if (200..=299).contains(&raw.status) && raw.body.ends_with("\n...[truncated]") {
            if limit <= 1 {
                return Err("Torbox cloud item exceeds the response size limit.".into());
            }
            limit = (limit / 2).max(1);
            continue;
        }
        let parsed: Option<TorboxEnvelope<Vec<TorboxCloudItemDto>>> = serde_json::from_str(&raw.body).ok();
        let value_parsed: Option<TorboxEnvelope<Value>> = serde_json::from_str(&raw.body).ok();
        if !(200..=299).contains(&raw.status)
            || parsed
                .as_ref()
                .is_some_and(|envelope| envelope.success == Some(false))
        {
            let value_envelope = value_parsed.unwrap_or_default();
            return Err(torbox_error(&value_envelope, raw.status, &raw.body));
        }
        let Some(envelope) = parsed else {
            return Err(format!("Unexpected response from Torbox (HTTP {}).", raw.status));
        };
        let page = envelope.data.unwrap_or_default();
        let page_len = page.len();
        items.extend(page);
        if page_len < limit {
            return Ok(items);
        }
        offset += page_len;
    }
}

async fn torbox_list_items(
    http: &HttpClient,
    base: &str,
    api_key: &str,
    provider_id: &str,
    provider_name: &str,
) -> Result<Vec<CloudLibraryItem>, String> {
    let mut result = Vec::new();
    for (kind, item_type) in [
        ("torrents", CloudLibraryItemType::Torrent),
        ("usenet", CloudLibraryItemType::Usenet),
        ("webdl", CloudLibraryItemType::WebDownload),
    ] {
        let dtos = torbox_list_cloud_kind(http, base, api_key, kind).await?;
        for dto in dtos {
            if let Some(item) = torbox_cloud_item(dto, provider_id, provider_name, item_type) {
                result.push(item);
            }
        }
    }
    Ok(result)
}

async fn torbox_resolve_playback(
    http: &HttpClient,
    base: &str,
    api_key: &str,
    item: &CloudLibraryItem,
    file: &CloudLibraryFile,
) -> CloudLibraryPlaybackResult {
    let (segment, id_param) = match item.kind {
        CloudLibraryItemType::Torrent => ("torrents", "torrent_id"),
        CloudLibraryItemType::Usenet => ("usenet", "usenet_id"),
        CloudLibraryItemType::WebDownload => ("webdl", "web_id"),
        CloudLibraryItemType::File => return CloudLibraryPlaybackResult::Failed { message: None },
    };
    let file_id = file.id.as_deref().unwrap_or_default();
    let query = query_string(&[
        ("token", Some(api_key.trim())),
        (id_param, Some(item.id.as_str())),
        ("file_id", Some(file_id)),
        ("zip_link", Some("false")),
        ("redirect", Some("false")),
        ("append_name", Some("false")),
    ]);
    let url = format!("{base}/v1/api/{segment}/requestdl?{query}");
    let headers = auth_headers(api_key);
    let raw = match send(http, "GET", &url, &headers, DEFAULT_RAW_RESPONSE_MAX_BYTES).await {
        Ok(raw) => raw,
        Err(message) => {
            return CloudLibraryPlaybackResult::Failed {
                message: Some(message),
            };
        }
    };
    let envelope: TorboxEnvelope<String> = serde_json::from_str(&raw.body).unwrap_or_default();
    if !(200..=299).contains(&raw.status) || envelope.success == Some(false) {
        let value_envelope: TorboxEnvelope<Value> = serde_json::from_str(&raw.body).unwrap_or_default();
        let message = first_non_blank(&[value_envelope.detail.as_deref(), value_envelope.error.as_deref()]);
        return CloudLibraryPlaybackResult::Failed { message };
    }
    let Some(link) = envelope.data.filter(|value| !value.trim().is_empty()) else {
        return CloudLibraryPlaybackResult::Failed { message: None };
    };
    CloudLibraryPlaybackResult::Success {
        url: link,
        filename: non_blank(&file.name),
        video_size_bytes: file.size_bytes,
    }
}

fn non_blank(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

// ---- Premiumize -----------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
struct PremiumizeListAllDto {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    files: Option<Vec<PremiumizeCloudFileDto>>,
}

#[derive(Debug, Deserialize)]
struct PremiumizeCloudFileDto {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    mime_type: Option<String>,
    #[serde(default)]
    link: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct PremiumizeItemDetailsDto {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    link: Option<String>,
}

struct PremiumizeMappedCloudFile {
    group_key: String,
    item_id: String,
    item_name: String,
    file: CloudLibraryFile,
}

fn premiumize_cloud_file(dto: &PremiumizeCloudFileDto) -> Option<PremiumizeMappedCloudFile> {
    let normalized_path = dto
        .path
        .as_deref()
        .map(|path| path.trim().trim_matches('/'))
        .filter(|path| !path.is_empty());
    let file_name = first_non_blank(&[dto.name.as_deref(), normalized_path.map(path_basename)])?;
    let file_id = dto.id.as_deref().map(str::trim).filter(|value| !value.is_empty());
    let playable = is_playable_cloud_file(&file_name, dto.mime_type.as_deref());
    let segments: Vec<&str> = normalized_path
        .map(|path| {
            path.split('/')
                .map(str::trim)
                .filter(|segment| !segment.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let top_level = segments.first().copied();
    let is_root_file = segments.len() <= 1;
    let item_name = if is_root_file {
        file_name.clone()
    } else {
        top_level.unwrap_or(&file_name).to_string()
    };
    let item_id = if is_root_file {
        format!(
            "file:{}",
            file_id.or(normalized_path).unwrap_or(file_name.as_str())
        )
    } else {
        format!("folder:{}", top_level.unwrap_or(&item_name))
    };
    let group_key = if is_root_file {
        item_id.clone()
    } else {
        format!("folder:{}", top_level.unwrap_or(&item_name))
    };
    Some(PremiumizeMappedCloudFile {
        group_key,
        item_id,
        item_name,
        file: CloudLibraryFile {
            id: file_id.map(str::to_string),
            name: file_name,
            size_bytes: dto.size,
            mime_type: dto.mime_type.clone(),
            playable,
            playback_url: dto
                .link
                .as_deref()
                .filter(|link| playable && !link.trim().is_empty())
                .map(str::to_string),
        },
    })
}

fn premiumize_cloud_items_from_files(
    files: Vec<PremiumizeCloudFileDto>,
    provider_id: &str,
    provider_name: &str,
) -> Vec<CloudLibraryItem> {
    let mut groups: Vec<(String, Vec<PremiumizeMappedCloudFile>)> = Vec::new();
    let mut group_index: BTreeMap<String, usize> = BTreeMap::new();
    for file in files.iter().filter_map(premiumize_cloud_file) {
        if let Some(index) = group_index.get(&file.group_key) {
            groups[*index].1.push(file);
        } else {
            group_index.insert(file.group_key.clone(), groups.len());
            groups.push((file.group_key.clone(), vec![file]));
        }
    }
    let mut items: Vec<CloudLibraryItem> = groups
        .into_iter()
        .filter_map(|(_, mut group)| {
            if group.is_empty() {
                return None;
            }
            let first = group.remove(0);
            let mut cloud_files: Vec<CloudLibraryFile> = std::iter::once(first.file)
                .chain(group.into_iter().map(|entry| entry.file))
                .collect();
            cloud_files.sort_by(|left, right| {
                (!left.playable)
                    .cmp(&(!right.playable))
                    .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            });
            let sizes: Vec<u64> = cloud_files.iter().filter_map(|file| file.size_bytes).collect();
            let size_bytes = (!sizes.is_empty()).then(|| sizes.into_iter().fold(0, u64::saturating_add));
            Some(CloudLibraryItem {
                provider_id: provider_id.to_string(),
                provider_name: provider_name.to_string(),
                id: first.item_id,
                kind: CloudLibraryItemType::File,
                name: first.item_name,
                status: Some("Ready".to_string()),
                size_bytes,
                progress_fraction: None,
                files: cloud_files,
            })
        })
        .collect();
    items.sort_by_key(|item| item.name.to_lowercase());
    items
}

async fn premiumize_list_items(
    http: &HttpClient,
    base: &str,
    api_key: &str,
    provider_id: &str,
    provider_name: &str,
) -> Result<Vec<CloudLibraryItem>, Option<String>> {
    let url = format!("{base}/api/item/listall");
    let headers = auth_headers(api_key);
    let raw = send(http, "GET", &url, &headers, DEFAULT_RAW_RESPONSE_MAX_BYTES)
        .await
        .map_err(Some)?;
    let body: PremiumizeListAllDto =
        serde_json::from_str(&raw.body).map_err(|_| Some("Unexpected response from Premiumize.".into()))?;
    if !(200..=299).contains(&raw.status)
        || body
            .status
            .as_deref()
            .is_some_and(|status| status.eq_ignore_ascii_case("error"))
    {
        return Err(first_non_blank(&[
            body.message.as_deref(),
            body.code.as_deref(),
            Some(raw.body.as_str()),
        ]));
    }
    Ok(premiumize_cloud_items_from_files(
        body.files
            .ok_or_else(|| Some("Premiumize did not return a file list.".into()))?,
        provider_id,
        provider_name,
    ))
}

async fn premiumize_resolve_playback(
    http: &HttpClient,
    base: &str,
    api_key: &str,
    file: &CloudLibraryFile,
) -> CloudLibraryPlaybackResult {
    if let Some(url) = file
        .playback_url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
    {
        return CloudLibraryPlaybackResult::Success {
            url: url.to_string(),
            filename: non_blank(&file.name),
            video_size_bytes: file.size_bytes,
        };
    }
    let Some(file_id) = file.id.as_deref().map(str::trim).filter(|id| !id.is_empty()) else {
        return CloudLibraryPlaybackResult::Failed { message: None };
    };
    let url = format!(
        "{base}/api/item/details?{}",
        query_string(&[("id", Some(file_id))])
    );
    let headers = auth_headers(api_key);
    let raw = match send(http, "GET", &url, &headers, DEFAULT_RAW_RESPONSE_MAX_BYTES).await {
        Ok(raw) => raw,
        Err(message) => {
            return CloudLibraryPlaybackResult::Failed {
                message: Some(message),
            };
        }
    };
    let body: PremiumizeItemDetailsDto = serde_json::from_str(&raw.body).unwrap_or_default();
    if !(200..=299).contains(&raw.status)
        || body
            .status
            .as_deref()
            .is_some_and(|status| status.eq_ignore_ascii_case("error"))
    {
        let message = first_non_blank(&[body.message.as_deref(), body.code.as_deref()]);
        return CloudLibraryPlaybackResult::Failed { message };
    }
    let Some(link) = body.link.filter(|link| !link.trim().is_empty()) else {
        return CloudLibraryPlaybackResult::Failed { message: None };
    };
    CloudLibraryPlaybackResult::Success {
        url: link,
        filename: body
            .name
            .as_deref()
            .and_then(non_blank)
            .or_else(|| non_blank(&file.name)),
        video_size_bytes: body.size.or(file.size_bytes),
    }
}

// ---- CloudLibraryStore / repository ---------------------------------------------------------

fn provider_name(provider_id: &str) -> String {
    crate::debrid::settings::provider_display_name(Some(provider_id))
}

async fn list_provider_items(
    http: &HttpClient,
    origins: &CloudListingOrigins,
    provider_id: &str,
    api_key: &str,
) -> Result<Vec<CloudLibraryItem>, Option<String>> {
    match provider_id {
        TORBOX_ID => torbox_list_items(
            http,
            &origins.torbox,
            api_key,
            provider_id,
            &provider_name(provider_id),
        )
        .await
        .map_err(Some),
        PREMIUMIZE_ID => {
            premiumize_list_items(
                http,
                &origins.premiumize,
                api_key,
                provider_id,
                &provider_name(provider_id),
            )
            .await
        }
        // `cloud_library_provider_unavailable`, as a `ui_text` marker.
        _ => Err(Some(nuvio_core::ui_text::marker_with(
            "cloud_library_provider_unavailable",
            &[&provider_name(provider_id)],
        ))),
    }
}

pub async fn refresh_cloud_library(http: &HttpClient, settings: &DebridSettings) -> CloudLibraryUiState {
    refresh_cloud_library_from(http, settings, &CloudListingOrigins::default()).await
}

pub async fn refresh_cloud_library_from(
    http: &HttpClient,
    settings: &DebridSettings,
    origins: &CloudListingOrigins,
) -> CloudLibraryUiState {
    if !settings.cloud_library_enabled {
        return CloudLibraryUiState::disabled();
    }
    let credentials: Vec<_> = settings
        .configured_services()
        .into_iter()
        .filter(|credential| {
            credential
                .provider
                .supports(DebridProviderCapability::CloudLibrary)
        })
        .collect();
    let mut providers = Vec::new();
    for credential in credentials {
        let provider_id = credential.provider.id;
        let name = provider_name(provider_id);
        let state = match list_provider_items(http, origins, provider_id, &credential.api_key).await {
            Ok(items) => CloudLibraryProviderState {
                provider_id: provider_id.to_string(),
                provider_name: name,
                is_loading: false,
                error_message: None,
                items,
            },
            Err(error) => CloudLibraryProviderState {
                provider_id: provider_id.to_string(),
                provider_name: name,
                is_loading: false,
                error_message: error,
                items: Vec::new(),
            },
        };
        providers.push(state);
    }
    CloudLibraryUiState {
        is_loaded: true,
        is_enabled: true,
        is_refreshing: false,
        providers,
    }
}

pub async fn resolve_cloud_library_playback(
    http: &HttpClient,
    settings: &DebridSettings,
    item: &CloudLibraryItem,
    file: &CloudLibraryFile,
) -> CloudLibraryPlaybackResult {
    resolve_cloud_library_playback_from(http, settings, item, file, &CloudListingOrigins::default()).await
}

/// Explicit provider origins are built-in, or literal localhost in isolated fixture injection.
/// Provider-supplied media URLs never enter this client as API requests.
pub async fn resolve_cloud_library_playback_from(
    http: &HttpClient,
    settings: &DebridSettings,
    item: &CloudLibraryItem,
    file: &CloudLibraryFile,
    origins: &CloudListingOrigins,
) -> CloudLibraryPlaybackResult {
    if !settings.cloud_library_enabled {
        return CloudLibraryPlaybackResult::Failed {
            message: Some(nuvio_core::ui_text::marker("cloud_library_playback_disabled")),
        };
    }
    if !file.playable {
        return CloudLibraryPlaybackResult::NotPlayable;
    }
    let credential = settings
        .configured_services()
        .into_iter()
        .find(|credential| credential.provider.id == item.provider_id);
    let Some(credential) = credential else {
        return CloudLibraryPlaybackResult::MissingCredentials;
    };
    if let Some(url) = file
        .playback_url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
    {
        return CloudLibraryPlaybackResult::Success {
            url: url.to_string(),
            filename: non_blank(&file.name),
            video_size_bytes: file.size_bytes,
        };
    }
    match item.provider_id.as_str() {
        TORBOX_ID => torbox_resolve_playback(http, &origins.torbox, &credential.api_key, item, file).await,
        PREMIUMIZE_ID => {
            premiumize_resolve_playback(http, &origins.premiumize, &credential.api_key, file).await
        }
        _ => CloudLibraryPlaybackResult::Failed { message: None },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn torbox_filename_prefers_usable_short_name_and_falls_back() {
        let dto = TorboxCloudFileDto {
            id: Some(Value::Number(7.into())),
            name: Some("/folder/Episode.mkv".into()),
            short_name: Some("Episode.mkv".into()),
            absolute_path: Some("/folder/Episode.mkv".into()),
            mimetype: Some("video/x-matroska".into()),
            mime_type: None,
            size: Some(10),
        };
        let file = torbox_cloud_file(&dto, Some("Season 1")).unwrap();
        assert_eq!(file.name, "Episode.mkv");
        assert_eq!(file.id.as_deref(), Some("7"));
        assert!(file.playable);
    }

    #[test]
    fn torbox_mime_prefers_mimetype_and_normalizes_like_kotlin() {
        let dto = TorboxCloudFileDto {
            id: Some(Value::String("1".into())),
            name: Some("Movie.mkv".into()),
            short_name: None,
            absolute_path: Some("/folder/Movie.mkv".into()),
            mimetype: Some("video/mp4".into()),
            mime_type: Some("text/plain".into()),
            size: Some(5),
        };
        let file = torbox_cloud_file(&dto, Some("folder")).unwrap();
        assert_eq!(file.mime_type.as_deref(), Some("video/mp4"));
        assert_eq!(normalize_display_name("folder/Name"), "folder name");
        assert_eq!(normalize_display_name("folder/Name.mkv"), "name");
        assert!(!is_usable_cloud_file_name("Name", None, Some("Name")));
    }

    #[test]
    fn premiumize_groups_root_files_and_folder_videos() {
        let files = vec![
            PremiumizeCloudFileDto {
                id: Some("a".into()),
                name: Some("movie.mkv".into()),
                path: Some("/movie.mkv".into()),
                size: Some(100),
                mime_type: None,
                link: Some("https://example/a".into()),
            },
            PremiumizeCloudFileDto {
                id: Some("b".into()),
                name: Some("first.mkv".into()),
                path: Some("/Show/first.mkv".into()),
                size: Some(20),
                mime_type: None,
                link: None,
            },
            PremiumizeCloudFileDto {
                id: Some("c".into()),
                name: Some("notes.txt".into()),
                path: Some("/Show/notes.txt".into()),
                size: Some(2),
                mime_type: Some("text/plain".into()),
                link: None,
            },
            PremiumizeCloudFileDto {
                id: Some("d".into()),
                name: Some("second.mkv".into()),
                path: Some("/Show/second.mkv".into()),
                size: Some(30),
                mime_type: None,
                link: None,
            },
        ];
        let items = premiumize_cloud_items_from_files(files, PREMIUMIZE_ID, "Premiumize");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "movie.mkv");
        assert_eq!(items[0].kind, CloudLibraryItemType::File);
        assert_eq!(items[0].status.as_deref(), Some("Ready"));
        assert_eq!(items[0].size_bytes, Some(100));
        assert_eq!(items[1].name, "Show");
        assert_eq!(items[1].size_bytes, Some(52));
        assert_eq!(items[1].files.len(), 3);
        assert!(items[1].files.iter().filter(|file| file.playable).count() == 2);
        assert_eq!(items[1].files.last().unwrap().name, "notes.txt");
        assert_eq!(
            items[0].playback_video_id(&items[0].files[0]),
            "premiumize:File:file:a:a"
        );
    }

    #[test]
    fn playback_guard_checks_playability_and_credentials() {
        let item = CloudLibraryItem {
            provider_id: TORBOX_ID.into(),
            provider_name: "Torbox".into(),
            id: "1".into(),
            kind: CloudLibraryItemType::Torrent,
            name: "Item".into(),
            status: None,
            size_bytes: None,
            progress_fraction: None,
            files: Vec::new(),
        };
        let settings = DebridSettings::default();
        let unplayable = CloudLibraryFile {
            id: None,
            name: "x.txt".into(),
            size_bytes: None,
            mime_type: None,
            playable: false,
            playback_url: None,
        };
        let file = CloudLibraryFile {
            playable: true,
            ..unplayable.clone()
        };
        let http = HttpClient::with_read_timeout(
            nuvio_net::NetConfig::default(),
            std::time::Duration::from_secs(1),
            std::time::Duration::from_secs(1),
        )
        .unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let unplayable_result = runtime.block_on(resolve_cloud_library_playback(
            &http,
            &settings,
            &item,
            &unplayable,
        ));
        assert_eq!(unplayable_result, CloudLibraryPlaybackResult::NotPlayable);
        let missing = runtime.block_on(resolve_cloud_library_playback(&http, &settings, &item, &file));
        assert_eq!(missing, CloudLibraryPlaybackResult::MissingCredentials);
        assert!(!CloudLibraryUiState::disabled().is_enabled);
    }

    #[test]
    fn playback_result_serializes_for_the_ui() {
        let success = serde_json::to_value(CloudLibraryPlaybackResult::Success {
            url: "https://example/file".into(),
            filename: Some("file.mkv".into()),
            video_size_bytes: Some(42),
        })
        .unwrap();
        assert_eq!(success["status"], "success");
        assert_eq!(success["videoSizeBytes"], 42);
        let failed = serde_json::to_value(CloudLibraryPlaybackResult::Failed { message: None }).unwrap();
        assert_eq!(failed["status"], "failed");
        assert!(failed["message"].is_null());
    }
}
