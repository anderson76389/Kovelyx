use std::io::{Cursor, Read};
use std::sync::LazyLock;
use std::time::Duration;

use nuvio_core::addons::ManagedAddon;
use nuvio_core::streams::{AddonSubtitle, StreamBehaviorHints};
use regex::Regex;
use serde_json::Value;
use url::Url;
use zip::ZipArchive;

#[cfg(test)]
mod tests;

use crate::AddonClient;
use crate::json::{array, text};
use crate::transport::{encode_path_segment, resource_url};

const MAX_BYTES: usize = 8 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);

pub struct Request {
    pub url: String,
    pub id: String,
    pub source: String,
}

fn canonical(kind: &str) -> String {
    if kind.eq_ignore_ascii_case("tv") {
        "series".into()
    } else {
        kind.to_ascii_lowercase()
    }
}

pub fn requests(
    addons: &[ManagedAddon],
    kind: &str,
    video: &str,
    hints: &StreamBehaviorHints,
    source: &str,
) -> Vec<Request> {
    if video.trim().is_empty() || video.starts_with("srv1:") {
        return Vec::new();
    }
    let kind = canonical(kind);
    let mut extras = Vec::new();
    if let Some(hash) = hints
        .video_hash
        .as_deref()
        .map(str::trim)
        .filter(|hash| !hash.is_empty())
    {
        extras.push(format!("videoHash={}", encode_path_segment(hash)));
    }
    if let Some(size) = hints.video_size.filter(|size| *size > 0) {
        extras.push(format!("videoSize={size}"));
    }
    let fallback = source
        .split('?')
        .next()
        .and_then(|path| path.rsplit('/').next())
        .filter(|name| name.contains('.'));
    if let Some(name) = hints
        .filename
        .as_deref()
        .or(fallback)
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        extras.push(format!("filename={}", encode_path_segment(name)));
    }
    let extras = extras.join("&");
    addons
        .iter()
        .filter(|addon| addon.is_active())
        .filter_map(|addon| {
            let manifest = addon.manifest.as_ref()?;
            manifest
                .resources
                .iter()
                .any(|resource| {
                    matches!(
                        resource.name.to_ascii_lowercase().as_str(),
                        "subtitle" | "subtitles"
                    ) && (resource.types.is_empty()
                        || resource.types.iter().any(|value| canonical(value) == kind))
                        && (resource.id_prefixes.is_empty()
                            || resource
                                .id_prefixes
                                .iter()
                                .any(|prefix| video.starts_with(prefix)))
                })
                .then(|| Request {
                    url: resource_url(&manifest.transport_url, "subtitles", &kind, video, Some(&extras)),
                    id: manifest.id.clone(),
                    source: addon.display_title(),
                })
        })
        .collect()
}

fn http_url(raw: &str) -> bool {
    Url::parse(raw).is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
}

impl Request {
    pub async fn fetch(&self, client: &AddonClient) -> Vec<AddonSubtitle> {
        let Ok(Ok(body)) = tokio::time::timeout(TIMEOUT, client.http().get_text(&self.url, &[], false)).await
        else {
            return Vec::new();
        };
        let Ok(Value::Object(root)) = serde_json::from_str(&body) else {
            return Vec::new();
        };
        array(&root, "subtitles")
            .iter()
            .enumerate()
            .filter_map(|(index, value)| {
                let object = value.as_object()?;
                let url = text(object, "url").filter(|url| http_url(url))?;
                let raw_language = ["lang", "language", "languageCode", "locale", "label"]
                    .iter()
                    .find_map(|key| text(object, key))
                    .unwrap_or_else(|| "unknown".into());
                let language = nuvio_core::languages::normalize_language_code(&raw_language)
                    .unwrap_or_else(|| raw_language.clone());
                let display = format!(
                    "{} ({})",
                    nuvio_core::languages::language_display_label(Some(&raw_language)),
                    self.source
                );
                let provided = text(object, "id");
                Some(AddonSubtitle {
                    id: provided.clone().unwrap_or_else(|| format!("{}_{index}", self.id)),
                    label: provided.filter(|value| value != &raw_language && value != &url),
                    title: text(object, "label"),
                    display,
                    source: self.source.clone(),
                    language,
                    url,
                })
            })
            .collect()
    }
}

pub struct SubtitleBody {
    pub bytes: Vec<u8>,
    pub extension: String,
}

fn extension(name: &str) -> Option<String> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "srt" | "ass" | "ssa" | "vtt" | "sub" | "smi" | "ttml"
    )
    .then_some(ext)
}

fn unpack(bytes: Vec<u8>, path: &str, episode: Option<(i32, i32)>) -> Option<SubtitleBody> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return None;
    }
    if !bytes.starts_with(b"PK") {
        if path.to_ascii_lowercase().ends_with(".zip") {
            return None;
        }
        return Some(SubtitleBody {
            bytes,
            extension: extension(path).unwrap_or_else(|| "srt".into()),
        });
    }
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|[^a-z0-9])(?:s(\d{1,3})[ ._-]*e|(\d{1,3})x)(\d{1,4})(?:[^0-9]|$)").unwrap()
    });
    let mut archive = ZipArchive::new(Cursor::new(bytes)).ok()?;
    if archive.len() > 1024 {
        return None;
    }
    let mut candidates = Vec::new();
    for index in 0..archive.len() {
        let file = archive.by_index_raw(index).ok()?;
        let Some(name) = file.enclosed_name() else {
            continue;
        };
        if !file.is_file()
            || name.starts_with("__MACOSX")
            || file.size() == 0
            || file.size() > MAX_BYTES as u64
        {
            continue;
        }
        let leaf = name.file_name()?.to_str()?;
        if leaf.starts_with('.') {
            continue;
        }
        let Some(ext) = extension(leaf) else { continue };
        let number = NUMBER.captures(leaf).and_then(|parts| {
            Some((
                parts.get(1).or_else(|| parts.get(2))?.as_str().parse().ok()?,
                parts[3].parse().ok()?,
            ))
        });
        candidates.push((index, ext, number));
    }
    let (index, ext, _) =
        match episode {
            Some(target) => candidates
                .iter()
                .find(|entry| entry.2 == Some(target))
                .or_else(|| match candidates.as_slice() {
                    [only] if only.2.is_none() => Some(only),
                    _ => None,
                })?,
            None => candidates.first()?,
        };
    let mut output = Vec::new();
    archive
        .by_index(*index)
        .ok()?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut output)
        .ok()?;
    (!output.is_empty() && output.len() <= MAX_BYTES).then(|| SubtitleBody {
        bytes: output,
        extension: ext.clone(),
    })
}

pub async fn download(client: &AddonClient, url: &str, episode: Option<(i32, i32)>) -> Option<SubtitleBody> {
    download_with_headers(client, url, episode, &[]).await
}

/// Subtitle download with per-subtitle request headers (for example proxy headers supplied by
/// a stream/add-on result).
pub async fn download_with_headers(
    client: &AddonClient,
    url: &str,
    episode: Option<(i32, i32)>,
    headers: &[(String, String)],
) -> Option<SubtitleBody> {
    if !http_url(url) {
        return None;
    }
    let response = tokio::time::timeout(TIMEOUT, client.http().get_binary(url, headers))
        .await
        .ok()?
        .ok()?;
    let path = Url::parse(url).ok()?.path().to_owned();
    tokio::task::spawn_blocking(move || unpack(response.bytes, &path, episode))
        .await
        .ok()?
}
