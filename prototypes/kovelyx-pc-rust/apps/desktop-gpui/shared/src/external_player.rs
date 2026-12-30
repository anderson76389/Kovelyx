//! Desktop external players: detection, command construction, launch and progress monitoring.
//!
//! Mirrors `ExternalPlayerPlatform.desktop.kt`, `VideoHandler.kt`, `WindowsVideoPlayers.kt`,
//! `LinuxVideoPlayers.kt`, `MpvPlaybackMonitor.kt`, `VlcPlaybackMonitor.kt`,
//! `ExternalPlaybackTracker.kt` and `ExternalPlaybackProgress.kt` at upstream `9419c682c`.

#[cfg(any(windows, test))]
use regex::Regex;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};
use url::Url;

use nuvio_addons::events::AddonPlayerAction;
use nuvio_core::PlayerPlaybackSnapshot;
use nuvio_core::reached_position_ms;
use nuvio_player::content_end::content_end_percent;
use nuvio_trackers::WatchProgressPlaybackSession;
use nuvio_trackers::completion::TRACKING_COMPLETION_BAR_PERCENT;
use nuvio_trackers::player_scrobbles::{
    PlayerScrobble, next_scrobble_playback_id, should_update_tracking_scrobble_after_seek,
};
use nuvio_trackers::tracking_media::TrackingScrobbleAction;

const MPV_HEADERS: &[&str] = &["user-agent", "referer", "referrer", "origin"];
const VLC_HEADERS: &[&str] = &["user-agent", "referer", "referrer"];
const SUBTITLE_FETCH_TIMEOUT_SECS: u64 = 5;
const SUBTITLE_MAX_BYTES: usize = 4 * 1024 * 1024;
const SUBTITLE_MAX_FILES: usize = 3;
/// The Streams screen loading overlay while an external launch prepares subtitles
/// (`StreamsRepository.setOverlayVisible(true, message)`); the payload is an i18n key.
pub const EVENT_EXTERNAL_PLAYER_OVERLAY: &str = "external-player-overlay";
const PROGRESS_SAVE_INTERVAL_MS: i64 = 10_000;
const SEEK_DEBOUNCE_MS: i64 = 700;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExternalPlayerApp {
    pub id: String,
    pub name: String,
    pub supported_headers: Vec<String>,
    pub supports_playback_options: bool,
}

impl ExternalPlayerApp {
    pub fn accepts_headers(&self, headers: &HashMap<String, String>) -> bool {
        let sanitized = sanitize_playback_headers(headers);
        if sanitized.is_empty() {
            return true;
        }
        sanitized.iter().all(|(key, value)| {
            self.supported_headers
                .iter()
                .any(|supported| supported.eq_ignore_ascii_case(key))
                && !value.chars().any(char::is_control)
                && !(key.eq_ignore_ascii_case("Origin") && value.contains(','))
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleInput {
    pub url: String,
    pub name: String,
    pub lang: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalPlaybackRequest {
    pub source_url: String,
    #[serde(default)]
    pub title: String,
    pub stream_title: Option<String>,
    #[serde(default)]
    pub source_headers: HashMap<String, String>,
    #[serde(default)]
    pub resume_position_ms: i64,
    pub subtitles: Option<Vec<SubtitleInput>>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub episode_title: Option<String>,
    pub skip_segments_json: Option<String>,
    /// `contentEndSeconds`: where the credits start, when the player that opened it knows.
    #[serde(default)]
    pub content_end_seconds: Option<f64>,
    pub duration_ms: Option<i64>,
    pub playback_session: Option<WatchProgressPlaybackSession>,
    #[serde(default)]
    pub behavior_hints: Option<nuvio_core::streams::StreamBehaviorHints>,
    /// The stream context menu's "Open in external player" (`StreamsScreen.kt:1198-1213`):
    /// `forceExternal` opens the external player whatever the Player Preference is
    /// (`StreamDestination.kt:947-950`).
    #[serde(default)]
    pub force_external: bool,
}

impl ExternalPlaybackRequest {
    pub fn build_player_title(&self, include_episode_title: bool) -> String {
        match (self.season, self.episode) {
            (Some(season), Some(episode)) => {
                let season_ep = format!("S{season:02}E{episode:02}");
                if include_episode_title
                    && self
                        .episode_title
                        .as_deref()
                        .is_some_and(|title| !title.trim().is_empty())
                {
                    format!(
                        "{} - {season_ep} - {}",
                        self.title,
                        self.episode_title.as_deref().unwrap_or_default()
                    )
                } else {
                    format!("{} - {season_ep}", self.title)
                }
            }
            _ => self.title.clone(),
        }
    }

    fn local_subtitles(&self) -> Vec<String> {
        self.subtitles
            .as_ref()
            .map(|list| {
                list.iter()
                    .filter_map(|subtitle| local_path(&subtitle.url))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ExternalPlayerOpenResult {
    Opened,
    NotConfigured,
    NoPlayerAvailable,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DesktopOs {
    Windows,
    MacOs,
    Linux,
    Unknown,
}

fn host_os() -> DesktopOs {
    if cfg!(windows) {
        DesktopOs::Windows
    } else if cfg!(target_os = "macos") {
        DesktopOs::MacOs
    } else if cfg!(target_os = "linux") {
        DesktopOs::Linux
    } else {
        DesktopOs::Unknown
    }
}

/// `sanitizePlaybackHeaders` from `PlayerEngine.kt`.
pub(crate) fn sanitize_playback_headers(headers: &HashMap<String, String>) -> HashMap<String, String> {
    nuvio_core::streams::sanitize_playback_headers(headers)
        .into_iter()
        .collect()
}

#[derive(Debug, Clone)]
struct VideoHandler {
    executable: PathBuf,
    name: String,
    arguments: Vec<String>,
}

#[derive(Debug, Clone)]
struct InstalledPlayer {
    app: ExternalPlayerApp,
    executable: PathBuf,
    arguments: Vec<String>,
    protocol: Option<String>,
    os: DesktopOs,
}

impl InstalledPlayer {
    fn command(&self, request: &ExternalPlaybackRequest) -> Option<Vec<String>> {
        let source = request.source_url.trim();
        let uri = Url::parse(source).ok()?;
        if source.starts_with("http:///") || source.starts_with("https:///") {
            return None;
        }
        let media = match uri.scheme().to_ascii_lowercase().as_str() {
            "http" | "https" => uri.host().map(|_| source.to_string())?,
            "file" => local_path(source)?,
            _ => return None,
        };
        if !self.app.accepts_headers(&request.source_headers) {
            return None;
        }
        if !self.app.supports_playback_options {
            return Some(if self.os == DesktopOs::MacOs && self.executable.is_dir() {
                vec![
                    "/usr/bin/open".to_string(),
                    "-W".to_string(),
                    "-a".to_string(),
                    self.executable.display().to_string(),
                    media,
                ]
            } else {
                let mut command = vec![self.executable.display().to_string()];
                command.extend(self.arguments.iter().cloned());
                command.push(media);
                command
            });
        }
        let headers: HashMap<String, String> = sanitize_playback_headers(&request.source_headers)
            .into_iter()
            .map(|(key, value)| (key.to_lowercase(), value))
            .collect();
        let user_agent = headers.get("user-agent").cloned();
        let referrer = headers
            .get("referer")
            .or_else(|| headers.get("referrer"))
            .cloned();
        let is_iina = self.protocol.as_deref() == Some("iina");
        let is_mpv = self.protocol.as_deref() == Some("mpv") || is_iina;
        let start = (request.resume_position_ms > 0).then(|| request.resume_position_ms as f64 / 1000.0);
        let title: String = request
            .build_player_title(true)
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        // `.mapNotNull { localPath(it.url) }.distinct()`: every repeat goes, not only adjacent ones.
        let mut subtitles = request.local_subtitles();
        let mut seen = std::collections::HashSet::new();
        subtitles.retain(|path| seen.insert(path.clone()));
        let mut command = vec![self.executable.display().to_string()];
        if is_mpv {
            let prefix = if is_iina { "--mpv-" } else { "--" };
            if is_iina {
                command.push("--no-stdin".into());
                command.push("--keep-running".into());
                if start.is_some() {
                    command.push("--mpv-resume-playback=no".into());
                }
            } else {
                command.push("--no-terminal".into());
            }
            if !title.trim().is_empty() {
                command.push(format!("{prefix}force-media-title={title}"));
            }
            if let Some(start) = start {
                command.push(format!("{prefix}start={start}"));
            }
            if let Some(user_agent) = user_agent {
                command.push(format!("{prefix}user-agent={user_agent}"));
            }
            if let Some(referrer) = referrer {
                command.push(format!("{prefix}referrer={referrer}"));
            }
            if is_iina {
                if let Some(origin) = headers.get("origin") {
                    command.push(format!("--mpv-http-header-fields=Origin: {origin}"));
                }
                if !subtitles.is_empty() {
                    let paths = subtitles
                        .iter()
                        .map(|path| path.replace(':', "\\:"))
                        .collect::<Vec<_>>()
                        .join(":");
                    command.push(format!("--mpv-sub-files={paths}"));
                }
            } else {
                if let Some(origin) = headers.get("origin") {
                    command.push(format!("--http-header-fields-append=Origin: {origin}"));
                }
                for subtitle in &subtitles {
                    command.push(format!("--sub-file={subtitle}"));
                }
            }
        } else {
            if self.os != DesktopOs::MacOs {
                command.push("--no-one-instance".into());
            }
            command.push("--play-and-exit".into());
            if !title.trim().is_empty() {
                command.push(format!("--meta-title={title}"));
            }
            if let Some(start) = start {
                command.push(format!("--start-time={start}"));
            }
            if let Some(referrer) = referrer {
                command.push(format!("--http-referrer={referrer}"));
            }
            if let Some(subtitle) = subtitles.first() {
                command.push(format!("--sub-file={subtitle}"));
            }
            if !is_iina {
                command.push("--".into());
            }
            command.push(media);
            if !is_mpv && let Some(user_agent) = user_agent {
                command.push(format!(":http-user-agent={user_agent}"));
            }
            return Some(command);
        }
        if !is_iina {
            command.push("--".into());
        }
        command.push(media);
        Some(command)
    }
}

#[cfg(any(windows, test))]
const VIDEO_EXTENSIONS: [&str; 7] = [".mp4", ".mkv", ".avi", ".mov", ".webm", ".m4v", ".m3u8"];

#[cfg(any(windows, test))]
trait RegistryReader {
    fn read(&self, path: &str, name: &str) -> Option<String>;
    fn names(&self, path: &str, subkeys: bool) -> Vec<String>;
}

#[cfg(any(windows, test))]
fn windows_video_handler(command: &str, name: Option<&str>) -> Option<VideoHandler> {
    static OPEN_COMMAND: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    static UNRELATED_APP: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let open_command = OPEN_COMMAND.get_or_init(|| {
        Regex::new(r#"(?i)^(?:"([^"]+\.exe)"|([^\s"]+\.exe))\s+((?:[-/][\w.=:/-]+\s+)*)(?:"%[1l*]"|%[1l*])$"#)
            .expect("windows open command regex")
    });
    let unrelated_app = UNRELATED_APP.get_or_init(|| {
        Regex::new(r"(?i)browser|editor|chrome|msedge|firefox|brave|opera|vivaldi|iexplore|notepad|photos|premiere|resolve|avidemux|handbrake|ffmpeg")
            .expect("unrelated app regex")
    });
    let captures = open_command.captures(command.trim())?;
    let quoted = captures.get(1).map(|value| value.as_str()).unwrap_or_default();
    let bare = captures.get(2).map(|value| value.as_str()).unwrap_or_default();
    let path = if !quoted.is_empty() { quoted } else { bare };
    if path.starts_with("\\\\") || path.starts_with("//") {
        return None;
    }
    let executable = PathBuf::from(path);
    if !executable.is_absolute() || !is_executable_file(&executable) {
        return None;
    }
    // `executable.nameWithoutExtension`: the label keeps the file's case, the shell check ignores it.
    let stem = executable
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
        .to_string();
    const SHELL_COMMANDS: [&str; 8] = [
        "cmd",
        "explorer",
        "rundll32",
        "powershell",
        "pwsh",
        "mshta",
        "cscript",
        "wscript",
    ];
    if SHELL_COMMANDS.contains(&stem.to_lowercase().as_str()) {
        return None;
    }
    let file_name = executable
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string();
    // `name?.takeUnless { it.isBlank() || it.startsWith('@') }`: the name is not trimmed.
    let label = name
        .filter(|value| !value.trim().is_empty() && !value.starts_with('@'))
        .map(str::to_string)
        .unwrap_or(stem);
    if unrelated_app.is_match(&label) || unrelated_app.is_match(&file_name) {
        return None;
    }
    let options = captures
        .get(3)
        .map(|value| value.as_str())
        .unwrap_or_default()
        .split_whitespace()
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect();
    Some(VideoHandler {
        executable,
        name: label,
        arguments: options,
    })
}

/// `Native.toString(value).ifEmpty { null }` (`WindowsVideoPlayers.kt:85`): the text up to the
/// first NUL. Some installers store a REG_SZ whose length counts extra NULs; `RegGetValueW` then
/// returns them inside the reported size, and a ProgId or command with a NUL in it would match no
/// key and no command line (TST-08).
#[cfg(any(windows, test))]
fn registry_string(units: &[u16]) -> Option<String> {
    let end = units.iter().position(|unit| *unit == 0).unwrap_or(units.len());
    let value = String::from_utf16_lossy(&units[..end]);
    (!value.is_empty()).then_some(value)
}

#[cfg(any(windows, test))]
fn put_if_absent(handlers: &mut Vec<(String, Option<String>)>, id: String, name: Option<String>) {
    if let Some((_, existing)) = handlers.iter_mut().find(|(existing, _)| *existing == id) {
        if existing.is_none() {
            *existing = name;
        }
        return;
    }
    handlers.push((id, name));
}

#[cfg(any(windows, test))]
fn windows_video_players_from(
    classes: &dyn RegistryReader,
    user: &dyn RegistryReader,
    machine: &dyn RegistryReader,
) -> Vec<VideoHandler> {
    let mut handlers: Vec<(String, Option<String>)> = Vec::new();
    let apps = "Software\\RegisteredApplications";
    let clients = "Software\\Clients\\Media";
    for root in [user, machine] {
        let mut paths: Vec<(String, Option<String>)> = root
            .names(apps, false)
            .into_iter()
            .map(|name| {
                let path = root.read(apps, &name);
                (name, path)
            })
            .collect();
        let mut client_paths: Vec<(String, Option<String>)> = root
            .names(clients, true)
            .into_iter()
            .map(|subkey| {
                let path = format!("{clients}\\{subkey}\\Capabilities");
                (subkey, Some(path))
            })
            .collect();
        paths.append(&mut client_paths);
        for (app, path) in paths {
            let Some(path) = path else { continue };
            for ext in VIDEO_EXTENSIONS {
                if let Some(id) = root.read(&format!("{path}\\FileAssociations"), ext) {
                    put_if_absent(&mut handlers, id, Some(app.clone()));
                }
            }
        }
    }
    for ext in VIDEO_EXTENSIONS {
        let choice =
            format!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\{ext}\\UserChoice");
        if let Some(id) = user.read(&choice, "ProgId") {
            put_if_absent(&mut handlers, id, None);
        }
        if let Some(id) = classes.read(ext, "") {
            put_if_absent(&mut handlers, id, None);
        }
        for id in classes.names(&format!("{ext}\\OpenWithProgids"), false) {
            put_if_absent(&mut handlers, id, None);
        }
    }
    for exe in classes.names("Applications", true) {
        let app = format!("Applications\\{exe}");
        let supported = classes
            .names(&format!("{app}\\SupportedTypes"), false)
            .iter()
            .any(|ext| VIDEO_EXTENSIONS.contains(&ext.to_lowercase().as_str()));
        if supported {
            let friendly = classes.read(&app, "FriendlyAppName");
            put_if_absent(&mut handlers, app, friendly);
        }
    }
    let mut result: Vec<VideoHandler> = Vec::new();
    let mut seen_paths: Vec<String> = Vec::new();
    for (id, name) in handlers {
        let Some(command) = classes.read(&format!("{id}\\shell\\open\\command"), "") else {
            continue;
        };
        let Some(handler) = windows_video_handler(&command, name.as_deref()) else {
            continue;
        };
        let key = handler.executable.display().to_string().to_lowercase();
        if seen_paths.contains(&key) {
            continue;
        }
        seen_paths.push(key);
        result.push(handler);
    }
    result
}

#[cfg(windows)]
mod win_registry {
    use super::RegistryReader;
    use std::ffi::c_void;

    type Hkey = *mut c_void;
    const HKEY_CLASSES_ROOT: i32 = -2147483648;
    const HKEY_CURRENT_USER: i32 = -2147483647;
    const HKEY_LOCAL_MACHINE: i32 = -2147483646;
    const KEY_READ: u32 = 0x20019;
    const RRF_RT_REG_SZ: u32 = 2;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegGetValueW(
            hkey: Hkey,
            subkey: *const u16,
            value: *const u16,
            flags: u32,
            value_type: *mut u32,
            data: *mut c_void,
            data_size: *mut u32,
        ) -> i32;
        fn RegOpenKeyExW(hkey: Hkey, subkey: *const u16, options: u32, sam: u32, result: *mut Hkey) -> i32;
        fn RegEnumValueW(
            hkey: Hkey,
            index: u32,
            value_name: *mut u16,
            value_name_len: *mut u32,
            reserved: *mut u32,
            value_type: *mut u32,
            data: *mut u8,
            data_size: *mut u32,
        ) -> i32;
        fn RegEnumKeyExW(
            hkey: Hkey,
            index: u32,
            subkey_name: *mut u16,
            subkey_name_len: *mut u32,
            reserved: *mut u32,
            class: *mut u16,
            class_len: *mut u32,
            last_write_time: *mut c_void,
        ) -> i32;
        fn RegCloseKey(hkey: Hkey) -> i32;
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn hive(root: i32) -> Hkey {
        (root as isize) as Hkey
    }

    pub(super) struct Registry {
        root: Hkey,
    }

    impl Registry {
        pub(super) fn new(root: i32) -> Self {
            Self { root: hive(root) }
        }
    }

    impl RegistryReader for Registry {
        fn read(&self, path: &str, name: &str) -> Option<String> {
            let path = wide(path);
            let name = wide(name);
            let mut buffer = vec![0u16; 2048];
            let mut size = (buffer.len() * std::mem::size_of::<u16>()) as u32;
            let rc = unsafe {
                RegGetValueW(
                    self.root,
                    path.as_ptr(),
                    name.as_ptr(),
                    RRF_RT_REG_SZ,
                    std::ptr::null_mut(),
                    buffer.as_mut_ptr().cast(),
                    &mut size,
                )
            };
            if rc != 0 {
                return None;
            }
            super::registry_string(&buffer[..(size as usize / 2).min(buffer.len())])
        }

        fn names(&self, path: &str, subkeys: bool) -> Vec<String> {
            let path = wide(path);
            let mut key: Hkey = std::ptr::null_mut();
            let opened = unsafe { RegOpenKeyExW(self.root, path.as_ptr(), 0, KEY_READ, &mut key) };
            if opened != 0 {
                return Vec::new();
            }
            let mut names = Vec::new();
            let mut index = 0u32;
            loop {
                let mut buffer = vec![0u16; 512];
                let mut len = buffer.len() as u32;
                let rc = unsafe {
                    if subkeys {
                        RegEnumKeyExW(
                            key,
                            index,
                            buffer.as_mut_ptr(),
                            &mut len,
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                        )
                    } else {
                        RegEnumValueW(
                            key,
                            index,
                            buffer.as_mut_ptr(),
                            &mut len,
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                        )
                    }
                };
                if rc != 0 {
                    break;
                }
                names.push(String::from_utf16_lossy(&buffer[..len as usize]));
                index += 1;
            }
            unsafe {
                RegCloseKey(key);
            }
            names
        }
    }

    pub(super) fn classes() -> Registry {
        Registry::new(HKEY_CLASSES_ROOT)
    }
    pub(super) fn user() -> Registry {
        Registry::new(HKEY_CURRENT_USER)
    }
    pub(super) fn machine() -> Registry {
        Registry::new(HKEY_LOCAL_MACHINE)
    }
}

#[cfg(windows)]
fn windows_video_players() -> Vec<VideoHandler> {
    let classes = win_registry::classes();
    let user = win_registry::user();
    let machine = win_registry::machine();
    windows_video_players_from(&classes, &user, &machine)
}

#[cfg(not(windows))]
fn windows_video_players() -> Vec<VideoHandler> {
    Vec::new()
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn linux_video_handler(
    name: &str,
    executable: &str,
    categories: Option<&str>,
    mime_types: &[String],
    desktop_file: Option<&str>,
    path_env: &str,
) -> Option<VideoHandler> {
    let categories = categories.unwrap_or_default();
    if !categories.split(';').any(|category| category == "Player")
        || !mime_types.iter().any(|mime| mime.starts_with("video/"))
    {
        return None;
    }
    let program = |command: &str| -> Option<PathBuf> {
        let path = PathBuf::from(command);
        if path.is_absolute() {
            return is_executable_file(&path).then_some(path);
        }
        if command.contains('/') {
            return None;
        }
        std::env::split_paths(path_env)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(command))
            .find(|candidate| is_executable_file(candidate))
    };
    let binary = program(executable)?;
    let binary_name = binary
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string();
    if !matches!(binary_name.as_str(), "flatpak" | "snap" | "env") {
        return Some(VideoHandler {
            executable: binary,
            name: name.to_string(),
            arguments: Vec::new(),
        });
    }
    let entry = desktop_file.map(PathBuf::from)?;
    if !entry.is_absolute() || !entry.is_file() {
        return None;
    }
    let label = if binary_name == "flatpak" {
        format!("{name} (Flatpak)")
    } else {
        name.to_string()
    };
    Some(VideoHandler {
        executable: program("gio")?,
        name: label,
        arguments: vec!["launch".into(), entry.display().to_string()],
    })
}

#[cfg(target_os = "linux")]
fn linux_desktop_handler(app: &gio_unix::DesktopAppInfo, path_env: &str) -> Option<VideoHandler> {
    use gtk::gio::prelude::*;

    if !app.should_show() {
        return None;
    }
    // g_app_info_get_executable can split a quoted path at the first space. Parse
    // the desktop Exec line for its program only; never run it through a shell.
    let argv = gtk::glib::shell_parse_argv(app.commandline()?).ok()?;
    let types: Vec<String> = app.supported_types().iter().map(ToString::to_string).collect();
    linux_video_handler(
        &app.name(),
        argv.first()?.to_str()?,
        app.categories().as_deref(),
        &types,
        app.filename().as_deref().and_then(Path::to_str),
        path_env,
    )
}

#[cfg(target_os = "linux")]
fn linux_video_players() -> Vec<VideoHandler> {
    use gtk::gio::{AppInfo, prelude::*};

    let path_env = std::env::var("PATH").unwrap_or_default();
    // GIO may return other AppInfo implementations. Only desktop entries expose
    // Categories and a filename suitable for `gio launch` (Flatpak/Snap wrappers).
    AppInfo::all()
        .into_iter()
        .filter_map(|app| app.downcast::<gio_unix::DesktopAppInfo>().ok())
        .filter_map(|app| linux_desktop_handler(&app, &path_env))
        .collect()
}

#[cfg(not(target_os = "linux"))]
fn linux_video_players() -> Vec<VideoHandler> {
    Vec::new()
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn plist_string(xml: &str, key: &str) -> Option<String> {
    let marker = format!("<key>{key}</key>");
    let start = xml.find(&marker)? + marker.len();
    let rest = &xml[start..];
    let open = rest.find("<string>")?;
    if rest[..open].contains('<') && !rest[..open].trim().is_empty() {
        // Another value type (array/dict/bool) appears before the string.
        if rest[..open].contains('<') {
            return None;
        }
    }
    let after = &rest[open + "<string>".len()..];
    let end = after.find("</string>")?;
    Some(after[..end].trim().to_string())
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn plist_has_viewer_document_type(xml: &str) -> bool {
    let marker = "<key>CFBundleDocumentTypes</key>";
    let Some(start) = xml.find(marker) else {
        return false;
    };
    let rest = &xml[start + marker.len()..];
    let Some(array_start) = rest.find("<array>") else {
        return false;
    };
    let after_array = &rest[array_start + "<array>".len()..];
    let Some(array_end) = after_array.find("</array>") else {
        return false;
    };
    let array = &after_array[..array_end];
    let mut position = 0;
    while let Some(open) = array[position..].find("<dict>") {
        let dict_start = position + open + "<dict>".len();
        let Some(close) = array[dict_start..].find("</dict>") else {
            break;
        };
        let dict = &array[dict_start..dict_start + close];
        if plist_string(dict, "CFBundleTypeRole").as_deref() == Some("Viewer") {
            return true;
        }
        position = dict_start + close + "</dict>".len();
    }
    false
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn macos_video_applications_in(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut result = Vec::new();
    let mut seen = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut bundles: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.is_dir() && path.extension().is_some_and(|ext| ext == "app"))
            .collect();
        bundles.sort();
        for bundle in bundles {
            let contents = bundle.join("Contents");
            let Ok(info) = std::fs::read_to_string(contents.join("Info.plist")) else {
                continue;
            };
            if let Some(category) = plist_string(&info, "LSApplicationCategoryType")
                && !category.is_empty()
                && category != "public.app-category.video"
            {
                continue;
            }
            let executable_name = plist_string(&info, "CFBundleExecutable").or_else(|| {
                bundle
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .map(str::to_string)
            });
            let Some(executable_name) = executable_name else {
                continue;
            };
            if !is_executable_file(&contents.join("MacOS").join(executable_name)) {
                continue;
            }
            if !plist_has_viewer_document_type(&info) {
                continue;
            }
            if seen.contains(&bundle) {
                continue;
            }
            seen.push(bundle.clone());
            result.push(bundle);
        }
    }
    result
}

#[cfg(target_os = "macos")]
fn macos_video_players() -> Vec<VideoHandler> {
    let home = std::env::var("HOME").map(PathBuf::from).ok();
    let mut dirs = vec![PathBuf::from("/Applications")];
    if let Some(home) = home {
        dirs.push(home.join("Applications"));
    }
    dirs.push(PathBuf::from("/System/Applications"));
    macos_video_applications_in(&dirs)
        .into_iter()
        .filter_map(|bundle| {
            let name = bundle.file_stem()?.to_str()?.to_string();
            Some(VideoHandler {
                executable: bundle,
                name,
                arguments: Vec::new(),
            })
        })
        .collect()
}

#[cfg(not(target_os = "macos"))]
fn macos_video_players() -> Vec<VideoHandler> {
    Vec::new()
}

/// `runCatching { … }.getOrDefault(emptyList())` around the registry, app-list and `.desktop`
/// scans (`WindowsVideoPlayers.kt:34,66`, `VideoHandler.kt:15-19`): a failure there leaves the
/// known locations, PATH and the custom player (TST-08).
fn registered_or_empty(scan: impl FnOnce() -> Vec<VideoHandler>) -> Vec<VideoHandler> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(scan)).unwrap_or_default()
}

fn platform_registered_video_players() -> Vec<VideoHandler> {
    registered_or_empty(platform_video_handlers)
}

fn platform_video_handlers() -> Vec<VideoHandler> {
    match host_os() {
        DesktopOs::Windows => windows_video_players(),
        DesktopOs::Linux => linux_video_players(),
        DesktopOs::MacOs => macos_video_players(),
        DesktopOs::Unknown => Vec::new(),
    }
}

fn local_path(url: &str) -> Option<String> {
    local_path_in(url, &crate::media_roots::trusted(), |path| path.is_file())
}

/// [`local_path`] with the trusted UNC roots and the file check passed in.
fn local_path_in(url: &str, trusted_unc_roots: &[String], is_file: impl Fn(&Path) -> bool) -> Option<String> {
    // SEC-05: refuse `file://host/…` before `to_file_path` + `is_file`, which would open an SMB
    // connection to that host (and send the user's NTLM hash on Windows). Fix review RSEC-01: a
    // file inside the app's data directory on a file server (folder redirection) is allowed.
    if !nuvio_core::media_source::is_allowed_player_source_in(url, trusted_unc_roots) {
        return None;
    }
    let parsed = Url::parse(url.trim()).ok()?;
    if parsed.scheme() != "file" {
        return None;
    }
    let path = parsed.to_file_path().ok()?;
    is_file(&path).then(|| path.display().to_string())
}

fn supported_headers(protocol: Option<&str>) -> Vec<String> {
    match protocol {
        Some("mpv") | Some("iina") => MPV_HEADERS.iter().map(|s| s.to_string()).collect(),
        Some("vlc") => VLC_HEADERS.iter().map(|s| s.to_string()).collect(),
        _ => Vec::new(),
    }
}

fn stable_id(prefix: &str, executable: &Path, arguments: &[String]) -> String {
    let key = format!("{}\0{}", executable.display(), arguments.join("\0"));
    let digest = Sha256::digest(key.as_bytes());
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("{prefix}-{hex}")
}

fn player_from_handler(handler: &VideoHandler, os: DesktopOs, custom: bool) -> Option<InstalledPlayer> {
    if !handler.executable.is_absolute() {
        return None;
    }
    let executable = if os == DesktopOs::MacOs
        && handler.executable.is_dir()
        && handler
            .executable
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    {
        // `VideoHandler.kt:73-81`: an iOS app wrapped for Apple silicon keeps its binaries and
        // Info.plist in `WrappedBundle`; a bundle without an executable file is not a player.
        let wrapped = Some(handler.executable.join("WrappedBundle")).filter(|path| path.is_dir());
        let contents = wrapped
            .clone()
            .unwrap_or_else(|| handler.executable.join("Contents"));
        if !contents.join("Info.plist").is_file() {
            return None;
        }
        let binaries = wrapped.unwrap_or_else(|| contents.join("MacOS"));
        let files: Vec<PathBuf> = std::fs::read_dir(&binaries)
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                    .filter(|path| is_executable_file(path))
                    .collect()
            })
            .unwrap_or_default();
        if files.is_empty() {
            return None;
        }
        files
            .into_iter()
            .find(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| ["iina-cli", "VLC", "mpv"].contains(&name))
            })
            .unwrap_or_else(|| handler.executable.clone())
    } else if is_executable_file(&handler.executable) {
        handler.executable.clone()
    } else {
        return None;
    };
    if os == DesktopOs::Windows
        && !executable
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return None;
    }
    let file_name = executable
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_lowercase();
    let stem = file_name.strip_suffix(".exe").unwrap_or(&file_name);
    let protocol = match stem {
        "mpv" => Some("mpv".to_string()),
        "vlc" => Some("vlc".to_string()),
        "iina-cli" if os == DesktopOs::MacOs => Some("iina".to_string()),
        _ => None,
    };
    let id = if custom {
        stable_id("custom", &executable, &handler.arguments)
    } else {
        protocol
            .clone()
            .unwrap_or_else(|| stable_id("app", &executable, &handler.arguments))
    };
    let label = match protocol.as_deref() {
        Some("mpv") => "mpv".to_string(),
        Some("vlc") => "VLC".to_string(),
        Some("iina") => "IINA".to_string(),
        _ => handler.name.clone(),
    };
    // `"$label (${executable.parentFile.name})"`: the folder that holds the chosen file (or bundle).
    let display_name = if custom && protocol.is_some() {
        let parent = handler
            .executable
            .parent()
            .and_then(|parent| parent.file_name())
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        format!("{label} ({parent})")
    } else {
        label
    };
    let headers = supported_headers(protocol.as_deref());
    let app = ExternalPlayerApp {
        id,
        name: display_name,
        supports_playback_options: !headers.is_empty(),
        supported_headers: headers,
    };
    Some(InstalledPlayer {
        app,
        executable,
        arguments: handler.arguments.clone(),
        protocol,
        os,
    })
}

/// `java.io.File` equality: case-insensitive on Windows (`WinNTFileSystem.compare`).
fn same_executable(os: DesktopOs, a: &Path, b: &Path) -> bool {
    if os == DesktopOs::Windows {
        a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// `ExternalPlayerPlatform.customPlayer` (`ExternalPlayerPlatform.desktop.kt:25-28`).
fn custom_handler(path: &Path) -> VideoHandler {
    let bundle_or_exe = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app") || ext.eq_ignore_ascii_case("exe"));
    let name = if bundle_or_exe {
        path.file_stem()
    } else {
        path.file_name()
    };
    VideoHandler {
        executable: path.to_path_buf(),
        name: name
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_string(),
        arguments: Vec::new(),
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        return metadata.permissions().mode() & 0o111 != 0;
    }
    #[allow(unreachable_code)]
    true
}

fn path_search(env: &HashMap<String, String>) -> Vec<PathBuf> {
    env.get("PATH")
        .map(|value| {
            std::env::split_paths(value)
                .filter(|path| path.is_absolute())
                .collect()
        })
        .unwrap_or_default()
}

fn detect_installed_players_in(
    os: DesktopOs,
    env: &HashMap<String, String>,
    home: &Path,
    handlers: &[VideoHandler],
) -> Vec<InstalledPlayer> {
    let known = [("mpv", "mpv"), ("vlc", "VLC"), ("iina", "IINA")];
    let mut players: Vec<InstalledPlayer> = Vec::new();
    for (id, name) in known {
        if id == "iina" && os != DesktopOs::MacOs {
            continue;
        }
        let binary = if id == "iina" { "iina-cli" } else { id };
        let mut candidates: Vec<PathBuf> = Vec::new();
        match os {
            DesktopOs::MacOs => {
                let executable = if id == "vlc" { "VLC" } else { binary };
                let bundle = format!("{name}.app/Contents/MacOS/{executable}");
                candidates.push(PathBuf::from("/Applications").join(&bundle));
                candidates.push(home.join("Applications").join(&bundle));
                candidates.push(PathBuf::from("/opt/homebrew/bin").join(binary));
                candidates.push(PathBuf::from("/usr/local/bin").join(binary));
            }
            DesktopOs::Windows => {
                let relative = if id == "vlc" {
                    "VideoLAN/VLC/vlc.exe"
                } else {
                    "mpv/mpv.exe"
                };
                // `File(parent, "a/b")` stores the path with the platform separator.
                let join = |base: &Path, relative: &str| -> PathBuf {
                    relative
                        .split('/')
                        .fold(base.to_path_buf(), |path, part| path.join(part))
                };
                for key in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
                    if let Some(base) = env.get(key) {
                        candidates.push(join(Path::new(base), relative));
                    }
                }
                if let Some(base) = env.get("LOCALAPPDATA") {
                    candidates.push(join(&Path::new(base).join("Programs"), relative));
                }
                candidates.push(join(home, &format!("scoop/apps/{id}/current/{id}.exe")));
            }
            DesktopOs::Linux => {
                candidates.push(PathBuf::from("/usr/bin").join(binary));
                candidates.push(PathBuf::from("/usr/local/bin").join(binary));
                candidates.push(PathBuf::from("/snap/bin").join(binary));
            }
            DesktopOs::Unknown => {}
        }
        let file_name = if os == DesktopOs::Windows {
            format!("{binary}.exe")
        } else {
            binary.to_string()
        };
        for dir in path_search(env) {
            candidates.push(dir.join(&file_name));
        }
        if let Some(executable) = candidates.into_iter().find(|path| is_executable_file(path)) {
            let handler = VideoHandler {
                executable,
                name: name.to_string(),
                arguments: Vec::new(),
            };
            if let Some(player) = player_from_handler(&handler, os, false)
                && player.app.id == id
            {
                players.push(player);
            }
        }
    }
    let mut discovered: Vec<InstalledPlayer> = handlers
        .iter()
        .filter_map(|handler| player_from_handler(handler, os, false))
        .collect();
    discovered.sort_by_key(|player| player.app.name.to_lowercase());
    for player in discovered {
        if !players.iter().any(|existing| existing.app.id == player.app.id) {
            players.push(player);
        }
    }
    players
}

fn installed_players(api: &crate::api::ApiState) -> Vec<InstalledPlayer> {
    let os = host_os();
    // A non-UTF-8 value in an unrelated environment variable must not abort playback.
    let env: HashMap<String, String> = [
        "PATH",
        "HOME",
        "USERPROFILE",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "LOCALAPPDATA",
    ]
    .into_iter()
    .filter_map(|key| std::env::var(key).ok().map(|value| (key.to_owned(), value)))
    .collect();
    let home = env
        .get("USERPROFILE")
        .or_else(|| env.get("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let handlers = platform_registered_video_players();
    let mut players = detect_installed_players_in(os, &env, &home, &handlers);
    if let Some(custom_path) = api
        .get_setting("desktop_custom_player_path")
        .ok()
        .flatten()
        .filter(|path| !path.trim().is_empty())
        && let Some(custom) = player_from_handler(&custom_handler(Path::new(&custom_path)), os, true)
    {
        players.retain(|player| !same_executable(os, &player.executable, &custom.executable));
        players.push(custom);
    }
    players
}

fn available_players(api: &crate::api::ApiState) -> Vec<InstalledPlayer> {
    installed_players(api)
}

/// `PlayerScreenRuntimeUi.kt:1644-1651` (`canOpenExternalPlayer`, desktop half):
/// party sync, torrent, server source, ClearKey, separate audio, server target.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ExternalPlayerEligibility {
    pub feature_supported: bool,
    pub party_synced: bool,
    pub torrent: bool,
    pub server_source: bool,
    pub clear_keys: bool,
    pub audio_url: bool,
    pub server_target: bool,
}

impl ExternalPlayerEligibility {
    fn allows(
        &self,
        players: &[InstalledPlayer],
        selected_id: Option<&str>,
        headers: &HashMap<String, String>,
    ) -> bool {
        if !self.feature_supported
            || self.party_synced
            || self.torrent
            || self.server_source
            || self.clear_keys
            || self.audio_url
            || self.server_target
        {
            return false;
        }
        let player = selected_id
            .and_then(|id| players.iter().find(|player| player.app.id == id))
            .or_else(|| players.first());
        player.is_some_and(|player| player.app.accepts_headers(headers))
    }
}

/// `PlayerSettingsRepository.kt:135-136`: `externalPlayerApp?.acceptsHeaders(headers)`, where
/// `externalPlayerApp` is the selected installed player, else the first installed
/// (`:396-403`). `desktop_external_player_enabled` only selects the always-open path.
pub(crate) fn request_eligibility(
    request: &crate::player_host::PlayerOpenRequest,
    party_synced: bool,
) -> ExternalPlayerEligibility {
    let server_source = request
        .stream
        .as_ref()
        .is_some_and(|stream| stream.addon_id.starts_with("server:"))
        || request
            .progress
            .as_ref()
            .and_then(|progress| progress.provider_addon_id.as_deref())
            .is_some_and(|id| id.starts_with("server:"));
    let clear_keys = request
        .stream
        .as_ref()
        .is_some_and(|stream| stream.behavior_hints.clear_keys.is_some())
        || request.behavior_hints.clear_keys.is_some();
    let audio_url = request
        .source_audio_url
        .as_deref()
        .is_some_and(|url| !url.trim().is_empty());
    ExternalPlayerEligibility {
        feature_supported: nuvio_core::app_feature_policy::DESKTOP.external_player_supported,
        party_synced,
        torrent: request.torrent.is_some() || request.source.starts_with("torrent://"),
        server_source,
        clear_keys,
        audio_url,
        server_target: request
            .stream
            .as_ref()
            .is_some_and(|stream| stream.server_target.is_some()),
    }
}

pub(crate) fn can_open_external(
    app: &AppHandle,
    request: &crate::player_host::PlayerOpenRequest,
    party_synced: bool,
) -> bool {
    if !nuvio_core::app_feature_policy::DESKTOP.external_player_supported {
        return false;
    }
    let Some(api) = app.state::<crate::auth::Shell>().active() else {
        return false;
    };
    let players = available_players(&api);
    let selected_id = api.get_setting("desktop_external_player_id").ok().flatten();
    let headers: HashMap<String, String> = request.headers.iter().cloned().collect();
    request_eligibility(request, party_synced).allows(&players, selected_id.as_deref(), &headers)
}

#[tauri::command]
pub fn external_players_list(
    api: crate::auth::ActiveApi,
    refresh: Option<bool>,
) -> Result<Vec<ExternalPlayerApp>, String> {
    let _ = refresh;
    let list = available_players(&api);
    Ok(list.into_iter().map(|player| player.app).collect())
}

fn pick_custom_player_file() -> Option<PathBuf> {
    let dialog = rfd::FileDialog::new();
    if host_os() == DesktopOs::Windows {
        dialog.add_filter("Executable", &["exe"]).pick_file()
    } else if host_os() == DesktopOs::MacOs {
        dialog.clone().pick_file().or_else(|| dialog.pick_folder())
    } else {
        dialog.pick_file()
    }
}

/// `ExternalPlayerPlatform.chooseCustomPlayer`. The native file dialog is modal and blocking, so it
/// runs on a blocking worker like the other pickers (`subtitle_font_import`): a non-async Tauri
/// command runs on the main thread, where the dialog could not open from the IPC handler (TST-06).
#[tauri::command]
pub async fn external_player_select_custom(
    api: crate::auth::ActiveApi,
) -> Result<Option<ExternalPlayerApp>, String> {
    let picked = tauri::async_runtime::spawn_blocking(pick_custom_player_file)
        .await
        .map_err(|error| error.to_string())?;
    let Some(path) = picked else {
        return Ok(None);
    };
    let os = host_os();
    let Some(player) = player_from_handler(&custom_handler(&path), os, true) else {
        return Err("invalid_external_player".to_string());
    };
    // `selectCustomPlayer`: a file that is already an installed (or the stored custom) player
    // selects that player and stores nothing.
    if let Some(existing) = available_players(&api)
        .into_iter()
        .find(|existing| same_executable(os, &existing.executable, &player.executable))
    {
        return Ok(Some(existing.app));
    }
    api.set_setting("desktop_custom_player_path", &path.display().to_string())
        .map_err(|error| error.to_string())?;
    Ok(Some(player.app))
}

fn filter_local_subtitles_by_targets(
    local: Vec<nuvio_core::streams::StreamSubtitle>,
    targets: &[String],
) -> Vec<SubtitleInput> {
    local
        .into_iter()
        .filter(|subtitle| {
            targets.iter().any(|target| {
                nuvio_player::subtitle_matching::matches_language_code(Some(&subtitle.language), target)
            })
        })
        .map(|subtitle| {
            let language = subtitle.language.clone();
            SubtitleInput {
                url: subtitle.url,
                name: subtitle.name.unwrap_or_else(|| language.clone()),
                lang: language,
            }
        })
        .collect()
}

/// `!preferredSubtitleLanguage.equals(SubtitleLanguageOption.NONE, ignoreCase = true)`.
fn preferred_subtitle_language_set(api: &crate::api::ApiState) -> bool {
    crate::api::load_subtitle_settings(api).is_ok_and(|settings| {
        !settings
            .preferred_language
            .trim()
            .eq_ignore_ascii_case(nuvio_player::languages::subtitle_option::NONE)
    })
}

async fn fetch_preferred_external_subtitles(
    api: &crate::api::ApiState,
    request: &ExternalPlaybackRequest,
) -> Option<Vec<SubtitleInput>> {
    let settings = crate::api::load_subtitle_settings(api).ok()?;
    if settings
        .preferred_language
        .trim()
        .eq_ignore_ascii_case(nuvio_player::languages::subtitle_option::NONE)
    {
        return None;
    }
    // `preferredSubtitleTargets(...).filterNot { it == SubtitleLanguageOption.FORCED }`.
    let targets: Vec<String> = nuvio_player::languages::preferred_subtitle_targets(
        &settings.preferred_language,
        settings.secondary_language.as_deref(),
        &nuvio_platform::device_language_tags(),
    )
    .into_iter()
    .filter(|target| target != nuvio_player::languages::subtitle_option::FORCED)
    .collect();
    if targets.is_empty() {
        return None;
    }
    let matches = |language: &str| {
        targets
            .iter()
            .any(|target| nuvio_player::subtitle_matching::matches_language_code(Some(language), target))
    };
    let local = crate::downloads::local_subtitles_for_uri(&request.source_url);
    if !local.is_empty() {
        // `.ifEmpty { null }`: no downloaded subtitle in those languages forwards none.
        let list = filter_local_subtitles_by_targets(local, &targets);
        return (!list.is_empty()).then_some(list);
    }
    let session = request.playback_session.as_ref();
    let kind = session
        .map(|session| session.content_type.clone())
        .filter(|kind| !kind.trim().is_empty())
        .or_else(|| {
            session
                .map(|session| session.parent_meta_type.clone())
                .filter(|kind| !kind.trim().is_empty())
        })?;
    let video_id = session
        .map(|session| session.video_id.clone())
        .filter(|id| !id.trim().is_empty())?;
    let addons = api.repository().load().ok()?;
    let hints = request.behavior_hints.clone().unwrap_or_default();
    let requests = nuvio_addons::subtitles::requests(&addons, &kind, &video_id, &hints, &request.source_url);
    if requests.is_empty() {
        return Some(Vec::new());
    }
    let client = api.addon_client();
    let fetched = tokio::time::timeout(Duration::from_secs(10), async {
        let mut fetched = Vec::new();
        for request in requests {
            fetched.extend(request.fetch(client).await);
        }
        fetched
    })
    .await
    .unwrap_or_default();
    let list: Vec<SubtitleInput> = fetched
        .into_iter()
        .filter(|subtitle| matches(&subtitle.language))
        .map(|subtitle| SubtitleInput {
            url: subtitle.url,
            name: subtitle.display,
            lang: subtitle.language,
        })
        .collect();
    Some(list)
}

async fn prepare_subtitles(request: &mut ExternalPlaybackRequest, cache_dir: &Path) -> Result<(), String> {
    let Some(subtitles) = request.subtitles.as_mut() else {
        return Ok(());
    };
    let client = reqwest::Client::builder()
        // `SubtitleCacheProvider` runs on the desktop OkHttp client, which names the app when the
        // subtitle has no User-Agent of its own (PR #1517).
        .user_agent(nuvio_core::app_user_agent::app_user_agent())
        .referer(false)
        .timeout(Duration::from_secs(SUBTITLE_FETCH_TIMEOUT_SECS))
        .build()
        .map_err(|error| error.to_string())?;
    let mut seen: Vec<String> = Vec::new();
    let mut prepared: Vec<SubtitleInput> = Vec::new();
    for subtitle in subtitles.iter() {
        let url = subtitle.url.trim().to_string();
        if url.is_empty() || seen.contains(&url) {
            continue;
        }
        if seen.len() >= SUBTITLE_MAX_FILES {
            break;
        }
        seen.push(url.clone());
        if let Some(local) = local_path(&url) {
            let mut item = subtitle.clone();
            item.url = Url::from_file_path(local)
                .map(|path| path.to_string())
                .unwrap_or(url);
            prepared.push(item);
            continue;
        }
        let parsed = match Url::parse(&url) {
            Ok(parsed) if matches!(parsed.scheme(), "http" | "https") => parsed,
            _ => continue,
        };
        let Ok(response) = client.get(parsed.clone()).send().await else {
            continue;
        };
        if !response.status().is_success() {
            continue;
        }
        let Ok(bytes) = response.bytes().await else {
            continue;
        };
        // `body.source().request(4 MiB)` refuses a body of 4 MiB or more.
        if bytes.is_empty() || bytes.len() >= SUBTITLE_MAX_BYTES {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if nuvio_player::autosync::parse_subtitle_cues(&text, Some(&url)).is_empty() {
            continue;
        }
        let extension = nuvio_player::autosync::subtitle_file_extension(&text, &url);
        let digest = Sha256::digest(url.as_bytes());
        let name = format!(
            "{}.{}",
            digest
                .iter()
                .take(8)
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>(),
            extension
        );
        if std::fs::create_dir_all(cache_dir).is_err() {
            continue;
        }
        let path = cache_dir.join(name);
        if std::fs::write(&path, &bytes).is_err() {
            continue;
        }
        let Some(local_url) = Url::from_file_path(&path).ok() else {
            continue;
        };
        let mut item = subtitle.clone();
        item.url = local_url.to_string();
        prepared.push(item);
    }
    *subtitles = prepared;
    Ok(())
}

fn subtitle_cache_dir(app: &AppHandle) -> PathBuf {
    crate::local_data_subdir(app, "Cache")
        .unwrap_or_else(std::env::temp_dir)
        .join("external-subtitles")
}

/// `openExternalPlayback`: `BingeGroupCacheRepository.save(parentMetaId, bingeGroup)`, with no
/// file name or info hash (`MainAppContent.kt:853-856`).
pub(crate) fn remember_binge_group(api: &crate::api::ApiState, request: &ExternalPlaybackRequest) {
    let parent_meta_id = request
        .playback_session
        .as_ref()
        .map(|session| session.parent_meta_id.as_str())
        .filter(|id| !id.trim().is_empty());
    let binge_group = request
        .behavior_hints
        .as_ref()
        .and_then(|hints| hints.binge_group.as_deref());
    if let (Some(parent_meta_id), Some(binge_group)) = (parent_meta_id, binge_group) {
        crate::stream_auto_play::save_binge_group(api, parent_meta_id, binge_group, None, None);
    }
}

/// Launches the selected external player. Shared by the streams UI and the in-player
/// `external` controls command.
async fn open_external_inner(
    app: &AppHandle,
    api: &crate::api::ApiState,
    mut request: ExternalPlaybackRequest,
    require_enabled: bool,
    streams_launch: bool,
) -> ExternalPlayerOpenResult {
    if !nuvio_core::app_feature_policy::DESKTOP.external_player_supported {
        return ExternalPlayerOpenResult::NotConfigured;
    }
    if require_enabled {
        let enabled = api
            .get_setting("desktop_external_player_enabled")
            .ok()
            .flatten()
            .is_some_and(|value| value == "true" || value == "1");
        if !enabled {
            return ExternalPlayerOpenResult::NotConfigured;
        }
    }
    remember_binge_group(api, &request);
    let players = available_players(api);
    if players.is_empty() {
        return ExternalPlayerOpenResult::NoPlayerAvailable;
    }
    let selected_id = api.get_setting("desktop_external_player_id").ok().flatten();
    let player = selected_id
        .as_deref()
        .and_then(|id| players.iter().find(|player| player.app.id == id))
        .cloned()
        .unwrap_or_else(|| players[0].clone());
    if player.app.id.is_empty() {
        return ExternalPlayerOpenResult::NotConfigured;
    }
    // `PlayerSettingsUiState.externalPlayerForwardSubtitles` (`PlayerSettingsRepository.kt:1517`):
    // the stored switch counts only for a player with playback options (mpv, VLC, IINA).
    let forward_subtitles = forwards_subtitles(forward_subtitles_setting(api), &player);
    if !forward_subtitles {
        request.subtitles = None;
    } else if streams_launch && preferred_subtitle_language_set(api) {
        // `openExternalPlayback` + `prepareExternalPlayerLaunch` (`MainAppContent.kt:859-876`,
        // `ExternalPlayerLaunchCoordinator.kt:47-77`): the downloaded episode's subtitles, else
        // the addons', in the preferred languages, then a local copy of each.
        let overlay = |message: Option<&str>| {
            let _ = tauri::Emitter::emit(app, EVENT_EXTERNAL_PLAYER_OVERLAY, message);
        };
        overlay(Some("streams_loading_subtitles"));
        overlay(Some("player_external_loading_subtitles"));
        if request.subtitles.as_ref().is_none_or(|list| list.is_empty()) {
            request.subtitles = fetch_preferred_external_subtitles(api, &request).await;
        }
        if request.subtitles.is_some() {
            overlay(Some("player_external_downloading_subtitles"));
        }
    }
    // The in-player button sends the subtitles it already has (`openInExternalPlayer`,
    // `PlayerScreenRuntimeUi.kt:1653-1697`) and only caches them.
    let cache_dir = subtitle_cache_dir(app);
    let _ = prepare_subtitles(&mut request, &cache_dir).await;
    let Some(command) = player.command(&request) else {
        return ExternalPlayerOpenResult::Failed;
    };
    match launch_process(app, &player, &request, command) {
        Ok(()) => ExternalPlayerOpenResult::Opened,
        Err(_) => ExternalPlayerOpenResult::Failed,
    }
}

/// Streams UI / `external_player_open` path: keeps the "always open externally" gate.
pub(crate) async fn open_external(
    app: &AppHandle,
    api: &crate::api::ApiState,
    request: ExternalPlaybackRequest,
) -> ExternalPlayerOpenResult {
    open_external_inner(app, api, request, true, true).await
}

/// The stream context menu's "Open in external player" (`forceExternal`): the Streams launch
/// without the "always open externally" gate.
pub(crate) async fn open_external_forced(
    app: &AppHandle,
    api: &crate::api::ApiState,
    request: ExternalPlaybackRequest,
) -> ExternalPlayerOpenResult {
    open_external_inner(app, api, request, false, true).await
}

/// In-player HUD `openInExternalPlayer` (`PlayerScreenRuntimeUi.kt:1653-1697`): the button is
/// available whenever any supported installed player can open the stream, regardless of
/// `desktop_external_player_enabled`.
pub async fn open_external_for_player(
    app: &AppHandle,
    api: &crate::api::ApiState,
    request: ExternalPlaybackRequest,
) -> ExternalPlayerOpenResult {
    open_external_inner(app, api, request, false, false).await
}

/// `externalPlayerForwardSubtitles && externalPlayerApp?.supportsPlaybackOptions != false`.
fn forwards_subtitles(stored: bool, player: &InstalledPlayer) -> bool {
    stored && player.app.supports_playback_options
}

/// The stored "Forward subtitles" switch (`external_player_forward_subtitles`).
pub(crate) fn forward_subtitles_setting(api: &crate::api::ApiState) -> bool {
    api.get_setting("external_player_forward_subtitles")
        .ok()
        .flatten()
        .is_some_and(|value| value == "true" || value == "1")
}

#[tauri::command]
pub async fn external_player_open(
    app: AppHandle,
    api: crate::auth::ActiveApi,
    mut request: ExternalPlaybackRequest,
) -> Result<ExternalPlayerOpenResult, String> {
    if let Some(session) = request.playback_session.as_mut() {
        let entries = app
            .state::<crate::auth::Shell>()
            .active()
            .map(|active| crate::watch_progress::current_entries(&app, &active))
            .unwrap_or_default();
        complete_external_request(&mut request.duration_ms, session, api.profile(), &entries);
    }
    if request.force_external {
        return Ok(open_external_forced(&app, &api, request).await);
    }
    Ok(open_external(&app, &api, request).await)
}

/// `PlayerLaunch.toExternalPlayerPlaybackRequest` (`AppNavigationSupport.kt:93-111`) and
/// `externalPlaybackSession` (`ExternalPlaybackProgress.kt:15-35`): the session belongs to the
/// active playback profile (`profileId = launch.profileId`, as `player_open` sets it), so the
/// monitored progress reaches that profile's Continue Watching (TST-07); `durationMs` falls back to
/// the duration saved for the video.
fn complete_external_request(
    duration_ms: &mut Option<i64>,
    session: &mut WatchProgressPlaybackSession,
    active_profile: i32,
    entries: &[nuvio_trackers::WatchProgressEntry],
) {
    session.profile_id = active_profile;
    if duration_ms.is_none() {
        let video_id = if session.video_id.trim().is_empty() {
            session.parent_meta_id.as_str()
        } else {
            session.video_id.as_str()
        };
        *duration_ms = nuvio_trackers::progress::progress_for_video(
            entries,
            video_id,
            Some(&session.parent_meta_id),
            session.season_number,
            session.episode_number,
        )
        .map(|entry| entry.duration_ms)
        .filter(|duration| *duration > 0);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackerEvent {
    Start,
    Pause,
    Stop,
    SeekStop,
    SeekStart,
}

impl TrackerEvent {
    fn scrobble_action(self) -> TrackingScrobbleAction {
        match self {
            Self::Start | Self::SeekStart => TrackingScrobbleAction::Start,
            Self::Pause => TrackingScrobbleAction::Pause,
            Self::Stop | Self::SeekStop => TrackingScrobbleAction::Stop,
        }
    }

    /// What the add-ons that follow the player are told: everything but a seek.
    fn addon_action(self) -> Option<AddonPlayerAction> {
        match self {
            Self::Start => Some(AddonPlayerAction::Start),
            Self::Pause => Some(AddonPlayerAction::Pause),
            Self::Stop => Some(AddonPlayerAction::Stop),
            Self::SeekStart | Self::SeekStop => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalPlaybackSample {
    pub position_ms: i64,
    pub duration_ms: i64,
    pub playing: bool,
    pub ended: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalPlaybackResult {
    pub position_ms: i64,
    pub duration_ms: i64,
    pub ended_by_user: bool,
    /// Without it nothing was watched, wherever the player would have started.
    pub has_played: bool,
}

/// How near the duration a position is the end itself.
const VERY_END_MS: i64 = 1_000;
/// The longest time between two samples of a player that plays.
const MAX_SAMPLE_GAP_MS: i64 = 2_000;

/// Port of `ExternalPlaybackTracker`; pure so the update/finish rules are unit tested.
pub struct ExternalPlaybackTracker {
    last: Option<ExternalPlaybackSample>,
    /// The last position the player moved on to while playing, or the first one it gave (REV-05).
    played_ms: i64,
    /// The last jump, until the player moves on from there.
    seek_target_ms: Option<i64>,
    /// The last sample is a jump onto the very end: a player that cannot read on after a seek reports
    /// the duration as its position.
    claims_end: bool,
    /// The position moved on while playing.
    has_played: bool,
    sampled_at: i64,
    saved_at: Option<i64>,
    /// Whether the last event told of a playing player; `None` before the start.
    told_playing: Option<bool>,
    /// When the last seek counts (`seekJob`).
    seek_due_at: Option<i64>,
}

impl ExternalPlaybackTracker {
    pub fn new(now_ms: i64) -> Self {
        Self {
            last: None,
            played_ms: 0,
            seek_target_ms: None,
            claims_end: false,
            has_played: false,
            sampled_at: now_ms,
            saved_at: None,
            told_playing: None,
            seek_due_at: None,
        }
    }

    pub fn update(
        &mut self,
        sample: ExternalPlaybackSample,
        now_ms: i64,
        on_save: &mut dyn FnMut(ExternalPlaybackSample, bool),
        on_event: &mut dyn FnMut(TrackerEvent, ExternalPlaybackSample, bool),
    ) {
        if sample.duration_ms <= 0
            || nuvio_trackers::progress::is_short_placeholder_duration(sample.duration_ms)
        {
            return;
        }
        let previous = self.last;
        if previous.is_some_and(|prev| prev.ended) || sample.position_ms < 0 {
            return;
        }
        if previous.is_none() && !sample.ended && (!sample.playing || sample.position_ms == 0) {
            return;
        }
        let elapsed = (now_ms - self.sampled_at).max(0);
        // REV-01: a stream that breaks also "ends" for the player, which may already have forgotten the
        // position. Away from the end it is a playback stopped where it got to.
        let reached = reached_position_ms(self.played_ms, self.seek_target_ms, sample.duration_ms);
        let reached_end = sample.ended
            && self.has_played
            && nuvio_trackers::completion::reached_end(reached, sample.duration_ms, None);
        let position = if reached_end {
            sample.duration_ms
        } else if sample.ended {
            reached
        } else {
            sample.position_ms.min(sample.duration_ms)
        };
        let current = ExternalPlaybackSample {
            position_ms: position,
            ended: reached_end,
            playing: sample.playing && !sample.ended,
            ..sample
        };
        self.last = Some(current);
        self.sampled_at = now_ms;
        if sample.ended {
            self.claims_end = false;
            self.seek_target_ms = None;
            self.seek_due_at = None;
            return;
        }
        let jump = current.position_ms
            - previous
                .map(|prev| prev.position_ms)
                .unwrap_or(current.position_ms);
        let sought = if current.playing {
            jump < -2_000 || jump > elapsed * 2 + 2_000
        } else {
            jump != 0
        };
        // Players report about twice a second while they play. A longer silence is a stall, and a jump
        // after it is not playback.
        let moved_on = previous.is_some_and(|prev| prev.playing)
            && jump > 0
            && jump <= elapsed.min(MAX_SAMPLE_GAP_MS) * 2 + 2_000;
        let is_very_end = current.duration_ms - current.position_ms <= VERY_END_MS;
        self.claims_end = is_very_end && !moved_on && (jump != 0 || self.claims_end);
        if moved_on {
            self.has_played = true;
            self.played_ms = current.position_ms;
            self.seek_target_ms = None;
        } else if previous.is_none() {
            self.played_ms = current.position_ms;
        } else if jump != 0 && !self.claims_end {
            self.seek_target_ms = Some(current.position_ms);
        }
        // Until the player moves on from the target of a seek, the playback is where it last played.
        let landed = self.landed();
        let reached = ExternalPlaybackSample {
            position_ms: if landed {
                current.position_ms
            } else {
                self.reached_ms()
            },
            ..current
        };
        // Upstream starts with the first sample. Here the position has to move on first, so a source that
        // gives nothing never shows as being watched (REV-06).
        let transition =
            self.has_played && self.told_playing != Some(current.playing) && (landed || !current.playing);
        if transition {
            self.seek_due_at = None;
            if !current.playing && self.told_playing.is_none() {
                on_event(TrackerEvent::Start, previous.unwrap_or(current), false);
            }
            on_event(
                if current.playing {
                    TrackerEvent::Start
                } else {
                    TrackerEvent::Pause
                },
                reached,
                false,
            );
            self.told_playing = Some(current.playing);
        } else if sought {
            self.seek_due_at = Some(now_ms + SEEK_DEBOUNCE_MS);
        } else if landed && self.seek_due_at.is_some_and(|due| now_ms >= due) {
            self.seek_due_at = None;
            self.after_seek(current, on_save, on_event);
        }
        let due = self
            .saved_at
            .is_none_or(|saved| now_ms - saved >= PROGRESS_SAVE_INTERVAL_MS);
        let periodic = landed && current.playing && due && self.seek_due_at.is_none();
        if transition || (self.has_played && periodic) {
            self.save(reached, !current.playing, on_save);
        }
    }

    /// The player moved on from its last jump.
    fn landed(&self) -> bool {
        self.seek_target_ms.is_none() && !self.claims_end
    }

    /// Where the playback is while a jump has not landed: a dead link leaves the player at the target
    /// or at the very end, and neither has played (REV-05).
    fn reached_ms(&self) -> i64 {
        self.seek_target_ms
            .map_or(self.played_ms, |target| target.min(self.played_ms))
    }

    /// `save`.
    fn save(
        &mut self,
        sample: ExternalPlaybackSample,
        sync_remote: bool,
        on_save: &mut dyn FnMut(ExternalPlaybackSample, bool),
    ) {
        if should_store_progress(sample.position_ms, sample.duration_ms) {
            self.saved_at = Some(self.sampled_at);
            on_save(sample, sync_remote);
        }
    }

    /// The body of `seekJob`: stores where the player is by now and, while it plays between 1 % and
    /// 80 %, restarts the trackers' session there. Upstream does so 700 ms after the jump; here it also
    /// waits until the player moves on from there.
    fn after_seek(
        &mut self,
        latest: ExternalPlaybackSample,
        on_save: &mut dyn FnMut(ExternalPlaybackSample, bool),
        on_event: &mut dyn FnMut(TrackerEvent, ExternalPlaybackSample, bool),
    ) {
        self.save(latest, true, on_save);
        let percent = latest.position_ms as f32 / latest.duration_ms as f32 * 100.0;
        if should_update_tracking_scrobble_after_seek(latest.playing, percent) {
            on_event(TrackerEvent::SeekStop, latest, true);
            on_event(TrackerEvent::SeekStart, latest, true);
        }
    }

    pub fn finish(&mut self) -> Option<ExternalPlaybackResult> {
        self.seek_due_at = None;
        let sample = self.last.take()?;
        Some(ExternalPlaybackResult {
            position_ms: if sample.ended || self.landed() {
                sample.position_ms
            } else {
                self.reached_ms()
            },
            duration_ms: sample.duration_ms,
            ended_by_user: !sample.ended,
            has_played: self.has_played,
        })
    }
}

fn should_store_progress(position_ms: i64, duration_ms: i64) -> bool {
    duration_ms > 0
        && position_ms >= 0
        && !nuvio_trackers::progress::is_short_placeholder_duration(duration_ms)
}

/// The scrobble of an external playback (`sendExternalPlaybackEvent`): a playback that began past
/// the completion bar opened no session.
fn external_scrobble(
    action: TrackingScrobbleAction,
    sample: ExternalPlaybackSample,
    start_position_ms: i64,
    content_end_seconds: Option<f64>,
    playback_id: i64,
) -> PlayerScrobble {
    let duration = sample.duration_ms as f64;
    let start_progress_percent = (sample.duration_ms > 0 && start_position_ms > 0)
        .then(|| start_position_ms as f64 / duration * 100.0);
    let started_past_the_bar = start_progress_percent.unwrap_or(0.0) >= TRACKING_COMPLETION_BAR_PERCENT;
    PlayerScrobble {
        action,
        progress_percent: if sample.duration_ms > 0 {
            (sample.position_ms as f64 / duration * 100.0).clamp(0.0, 100.0)
        } else {
            100.0
        },
        content_end_percent: content_end_percent(content_end_seconds, sample.duration_ms),
        sessionless: started_past_the_bar,
        has_playback_session: !started_past_the_bar,
        start_progress_percent,
        playback_id,
    }
}

struct LiveSink {
    app: AppHandle,
    session: WatchProgressPlaybackSession,
    start_position_ms: i64,
    content_end_seconds: Option<f64>,
    playback_id: i64,
    /// `pendingEvent`: events reach the trackers one after another.
    events: tokio::sync::mpsc::UnboundedSender<(PlayerScrobble, bool)>,
}

/// Sends the scrobbles of one external playback in order, until its monitor ends.
fn spawn_scrobbles(
    app: &AppHandle,
    session: &WatchProgressPlaybackSession,
) -> tokio::sync::mpsc::UnboundedSender<(PlayerScrobble, bool)> {
    let (sender, mut events) = tokio::sync::mpsc::unbounded_channel::<(PlayerScrobble, bool)>();
    let app = app.clone();
    let profile_id = session.profile_id;
    let media = crate::mdblist_tracking::playback_reference(session);
    tauri::async_runtime::spawn(async move {
        while let Some((scrobble, seek)) = events.recv().await {
            if !media.has_resolvable_identity() {
                continue;
            }
            let event = scrobble.event(media.clone());
            if seek {
                crate::tracking_scrobble::scrobble_seek(&app, profile_id, scrobble.action, &event).await;
            } else {
                crate::tracking_scrobble::dispatch(&app, profile_id, scrobble.action, &event).await;
            }
        }
    });
    sender
}

impl LiveSink {
    fn save(&mut self, sample: ExternalPlaybackSample, sync_remote: bool) {
        let snapshot = PlayerPlaybackSnapshot {
            duration_ms: sample.duration_ms,
            position_ms: sample.position_ms,
            paused: !sample.playing,
            loading: false,
            has_played: true,
            ended: sample.ended,
            ..Default::default()
        };
        crate::watch_progress::record_playback(
            &self.app,
            &self.session,
            &snapshot,
            sync_remote,
            content_end_percent(self.content_end_seconds, sample.duration_ms),
        );
    }

    fn finalize(&mut self, result: ExternalPlaybackResult) {
        if !result.has_played {
            return;
        }
        if result.position_ms <= 0 && result.ended_by_user {
            if result.duration_ms > 0 {
                self.event(
                    TrackerEvent::Stop,
                    ExternalPlaybackSample {
                        position_ms: 0,
                        duration_ms: result.duration_ms,
                        playing: false,
                        ended: false,
                    },
                    false,
                );
            }
            return;
        }
        if result.duration_ms <= 0
            || nuvio_trackers::progress::is_short_placeholder_duration(result.duration_ms)
        {
            return;
        }
        let snapshot = PlayerPlaybackSnapshot {
            duration_ms: result.duration_ms,
            position_ms: result.position_ms,
            paused: true,
            loading: false,
            has_played: true,
            ended: !result.ended_by_user,
            ..Default::default()
        };
        crate::watch_progress::record_playback(
            &self.app,
            &self.session,
            &snapshot,
            true,
            content_end_percent(self.content_end_seconds, result.duration_ms),
        );
        if result.duration_ms > 0 {
            let position = if result.ended_by_user {
                result.position_ms
            } else {
                result.duration_ms
            };
            let sample = ExternalPlaybackSample {
                position_ms: position,
                duration_ms: result.duration_ms,
                playing: false,
                ended: !result.ended_by_user,
            };
            self.event(TrackerEvent::Stop, sample, false);
        }
    }

    /// `sendExternalPlaybackEvent`.
    fn event(&mut self, event: TrackerEvent, sample: ExternalPlaybackSample, seek: bool) {
        let is_active_profile = self
            .app
            .state::<crate::auth::Shell>()
            .active()
            .is_some_and(|api| api.profile() == self.session.profile_id);
        if !is_active_profile
            || sample.duration_ms <= 0
            || nuvio_trackers::progress::is_short_placeholder_duration(sample.duration_ms)
        {
            return;
        }
        if let Some(action) = event.addon_action() {
            crate::addon_events::dispatch_player(
                &self.app,
                &self.session.content_type,
                &self.session.video_id,
                action,
                sample.position_ms,
                sample.duration_ms,
            );
        }
        let scrobble = external_scrobble(
            event.scrobble_action(),
            sample,
            self.start_position_ms,
            self.content_end_seconds,
            self.playback_id,
        );
        let _ = self.events.send((scrobble, seek));
    }
}

struct MonitorConfig {
    endpoint: Option<String>,
    // Keep the private IPC directory alive until monitoring ends, including early exits.
    _socket_dir: Option<tempfile::TempDir>,
    vlc_port: Option<u16>,
    vlc_password: Option<String>,
}

fn prepare_monitor(protocol: Option<&str>, track_progress: bool) -> (MonitorConfig, Vec<String>) {
    let mut extra_args = Vec::new();
    let mut config = MonitorConfig {
        endpoint: None,
        _socket_dir: None,
        vlc_port: None,
        vlc_password: None,
    };
    if !track_progress {
        return (config, extra_args);
    }
    match protocol {
        Some("mpv") | Some("iina") => {
            let (endpoint, socket_dir) = if host_os() == DesktopOs::Windows {
                let id = uuid::Uuid::new_v4().simple().to_string();
                (format!(r"\\.\pipe\mpv-{id}"), None)
            } else {
                // A short path fits sockaddr_un, even with a long TMPDIR. Never expose
                // mpv's unauthenticated control socket in a pre-existing directory.
                let mut builder = tempfile::Builder::new();
                builder.prefix("nuvio-mpv-");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    builder.permissions(std::fs::Permissions::from_mode(0o700));
                }
                let Ok(dir) = builder.tempdir_in("/tmp") else {
                    log::warn!("cannot create private mpv IPC directory; progress tracking disabled");
                    return (config, extra_args);
                };
                (dir.path().join("ipc").display().to_string(), Some(dir))
            };
            let flag = if protocol == Some("iina") {
                "--mpv-input-ipc-server"
            } else {
                "--input-ipc-server"
            };
            extra_args.push(format!("{flag}={endpoint}"));
            config.endpoint = Some(endpoint);
            config._socket_dir = socket_dir;
        }
        Some("vlc") => {
            if host_os() == DesktopOs::Windows {
                if let Ok(listener) = std::net::TcpListener::bind("127.0.0.1:0")
                    && let Ok(address) = listener.local_addr()
                {
                    let port = address.port();
                    let password = uuid::Uuid::new_v4().to_string();
                    extra_args.push("--extraintf=luacli".into());
                    extra_args.push(format!(
                        "--lua-config=cli={{host='telnet://127.0.0.1:{port}',password='{password}'}}"
                    ));
                    config.vlc_port = Some(port);
                    config.vlc_password = Some(password);
                }
            } else {
                extra_args.push("--extraintf=luacli".into());
                extra_args.push("--lua-config=cli={host='*console'}".into());
            }
        }
        _ => {}
    }
    (config, extra_args)
}

fn launch_process(
    app: &AppHandle,
    player: &InstalledPlayer,
    request: &ExternalPlaybackRequest,
    command: Vec<String>,
) -> Result<(), String> {
    let Some((program, args)) = command.split_first() else {
        return Err("empty command".into());
    };
    let session = request.playback_session.clone();
    let (monitor, extra_args) = prepare_monitor(player.protocol.as_deref(), session.is_some());
    let mut full_args = args.to_vec();
    if !extra_args.is_empty() {
        full_args.splice(0..0, extra_args);
    }
    let mut cmd = Command::new(program);
    cmd.args(&full_args);
    match player.protocol.as_deref() {
        Some("vlc") if session.is_some() => {
            cmd.stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .stdin(Stdio::piped());
        }
        _ => {
            cmd.stdout(Stdio::null())
                .stderr(Stdio::null())
                .stdin(Stdio::null());
        }
    }
    let mut child = cmd.spawn().map_err(|error| error.to_string())?;
    if let Some(session) = session {
        let protocol = player.protocol.clone();
        let app = app.clone();
        let request = request.clone();
        std::thread::spawn(move || {
            run_monitor(app, protocol, monitor, request, session, &mut child);
            // A monitor can detach before the player exits, e.g. after playlist changes.
            #[cfg(unix)]
            let _ = child.wait();
        });
    } else {
        // Dropping Child alone leaves a zombie on Linux. Never block the UI waiting.
        #[cfg(unix)]
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
    Ok(())
}

fn run_monitor(
    app: AppHandle,
    protocol: Option<String>,
    monitor: MonitorConfig,
    request: ExternalPlaybackRequest,
    session: WatchProgressPlaybackSession,
    child: &mut Child,
) {
    let sink = RefCell::new(LiveSink {
        events: spawn_scrobbles(&app, &session),
        app,
        session,
        start_position_ms: request.resume_position_ms,
        content_end_seconds: request.content_end_seconds,
        playback_id: next_scrobble_playback_id(now_ms()),
    });
    let mut tracker = ExternalPlaybackTracker::new(now_ms());
    let handle_sample = |sample: ExternalPlaybackSample, tracker: &mut ExternalPlaybackTracker| {
        let now = now_ms();
        tracker.update(
            sample,
            now,
            &mut |value, sync_remote| sink.borrow_mut().save(value, sync_remote),
            &mut |event, value, seek| sink.borrow_mut().event(event, value, seek),
        );
    };
    match protocol.as_deref() {
        Some("mpv") | Some("iina") => {
            if let Some(endpoint) = monitor.endpoint.as_deref() {
                monitor_mpv(&request, endpoint, child, &mut |sample| {
                    handle_sample(sample, &mut tracker);
                });
            }
        }
        Some("vlc") => {
            monitor_vlc(&request, &monitor, child, &mut |sample| {
                handle_sample(sample, &mut tracker);
            });
        }
        _ => {}
    }
    if let Some(result) = tracker.finish() {
        sink.borrow_mut().finalize(result);
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(windows)]
fn connect_mpv(endpoint: &str) -> Option<Box<dyn ReadWrite>> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(endpoint)
        .ok()?;
    Some(Box::new(file))
}

#[cfg(unix)]
fn connect_mpv(endpoint: &str) -> Option<Box<dyn ReadWrite>> {
    use std::os::unix::net::UnixStream;
    let stream = UnixStream::connect(endpoint).ok()?;
    Some(Box::new(stream))
}

#[cfg(not(any(windows, unix)))]
fn connect_mpv(_endpoint: &str) -> Option<Box<dyn ReadWrite>> {
    None
}

trait ReadWrite: Read + Write {}
impl<T: Read + Write> ReadWrite for T {}

fn parse_ms(value: &str) -> Option<i64> {
    value
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| (value * 1000.0).round() as i64)
}

fn file_uri_path(uri: &str) -> Option<PathBuf> {
    let parsed = Url::parse(uri).ok()?;
    if parsed.scheme().eq_ignore_ascii_case("file") {
        parsed.to_file_path().ok()
    } else {
        None
    }
}

/// MpvEvents from MpvPlaybackMonitor.kt: matches the requested source, follows
/// playlist start/end/shutdown events and rejects another file after detach.
struct MpvEvents {
    source: String,
    matched: bool,
    duration_ms: i64,
    position_ms: Option<i64>,
    paused: bool,
    last_update_ms: i64,
    previous: Option<ExternalPlaybackSample>,
}

impl MpvEvents {
    fn new(request: &ExternalPlaybackRequest) -> Self {
        Self {
            source: request.source_url.trim().to_string(),
            matched: false,
            duration_ms: request.duration_ms.unwrap_or(0),
            position_ms: None,
            paused: false,
            last_update_ms: 0,
            previous: None,
        }
    }

    fn matches_source(&self, path: &str) -> bool {
        if path == self.source {
            return true;
        }
        let Ok(uri) = Url::parse(&self.source) else {
            return false;
        };
        if uri.scheme().eq_ignore_ascii_case("file") {
            let requested = uri.to_file_path().ok();
            let candidate = if path.to_ascii_lowercase().starts_with("file:") {
                file_uri_path(path)
            } else {
                Some(PathBuf::from(path))
            };
            requested.is_some() && requested == candidate
        } else {
            path == uri.as_str()
        }
    }

    fn accept(&mut self, line: &str, now_ms: i64, on_sample: &mut dyn FnMut(ExternalPlaybackSample)) -> bool {
        let Ok(serde_json::Value::Object(event)) = serde_json::from_str(line) else {
            return false;
        };
        let string_value = |key: &str| -> Option<String> {
            match event.get(key)? {
                serde_json::Value::String(value) => Some(value.clone()),
                serde_json::Value::Number(value) => Some(value.to_string()),
                serde_json::Value::Bool(value) => Some(value.to_string()),
                _ => None,
            }
        };
        match string_value("event").as_deref() {
            Some("shutdown") => return self.finish(false, now_ms, on_sample),
            Some("start-file") => {
                if self.matched {
                    return self.finish(false, now_ms, on_sample);
                }
            }
            Some("end-file") => {
                if self.matched {
                    return self.finish(
                        string_value("reason").as_deref() == Some("eof"),
                        now_ms,
                        on_sample,
                    );
                }
            }
            Some("property-change") => {
                let Some(data) = string_value("data") else {
                    return false;
                };
                match string_value("name").as_deref() {
                    Some("path") => {
                        if !self.matches_source(&data) {
                            return self.finish(false, now_ms, on_sample);
                        }
                        self.matched = true;
                    }
                    Some("duration") => {
                        let Some(duration) = parse_ms(&data).filter(|duration| *duration > 0) else {
                            return false;
                        };
                        self.duration_ms = duration;
                    }
                    Some("time-pos") => {
                        let Some(position) = parse_ms(&data) else {
                            return false;
                        };
                        self.position_ms = Some(position);
                    }
                    Some("pause") => {
                        self.paused = match data.as_str() {
                            "true" => true,
                            "false" => false,
                            _ => return false,
                        };
                    }
                    Some("eof-reached") => {
                        if self.matched && data == "true" {
                            return self.finish(true, now_ms, on_sample);
                        }
                        return false;
                    }
                    _ => return false,
                }
            }
            _ => {}
        }
        false
    }

    fn finish(
        &mut self,
        ended: bool,
        now_ms: i64,
        on_sample: &mut dyn FnMut(ExternalPlaybackSample),
    ) -> bool {
        self.flush(true, ended, now_ms, on_sample);
        true
    }

    fn flush(
        &mut self,
        finishing: bool,
        ended: bool,
        now_ms: i64,
        on_sample: &mut dyn FnMut(ExternalPlaybackSample),
    ) {
        let Some(current) = self.position_ms else {
            return;
        };
        if !self.matched || self.duration_ms <= 0 {
            return;
        }
        if !finishing
            && !self.paused
            && self.previous.is_some_and(|previous| previous.playing)
            && now_ms - self.last_update_ms < 500
        {
            return;
        }
        let playing = if ended {
            self.previous
                .map(|previous| previous.playing)
                .unwrap_or(!self.paused)
        } else {
            !self.paused
        };
        let sample = ExternalPlaybackSample {
            position_ms: if ended {
                self.duration_ms
            } else {
                current.min(self.duration_ms)
            },
            duration_ms: self.duration_ms,
            playing,
            ended,
        };
        if self.previous == Some(sample) {
            return;
        }
        on_sample(sample);
        self.previous = Some(sample);
        self.last_update_ms = now_ms;
    }
}

fn monitor_mpv(
    request: &ExternalPlaybackRequest,
    endpoint: &str,
    child: &mut Child,
    on_sample: &mut dyn FnMut(ExternalPlaybackSample),
) {
    let deadline = Instant::now() + Duration::from_secs(15);
    let stream = loop {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        if let Some(stream) = connect_mpv(endpoint) {
            break stream;
        }
        if Instant::now() >= deadline {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    collect_mpv_events(request, stream, on_sample);
}

fn collect_mpv_events(
    request: &ExternalPlaybackRequest,
    mut stream: impl Read + Write,
    on_sample: &mut dyn FnMut(ExternalPlaybackSample),
) {
    let queries = concat!(
        "{\"command\":[\"observe_property\",0,\"path\"]}\n",
        "{\"command\":[\"observe_property\",1,\"duration\"]}\n",
        "{\"command\":[\"observe_property\",2,\"pause\"]}\n",
        "{\"command\":[\"observe_property\",3,\"time-pos\"]}\n",
        "{\"command\":[\"observe_property\",4,\"eof-reached\"]}\n"
    );
    if stream.write_all(queries.as_bytes()).is_err() {
        return;
    }
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let mut events = MpvEvents::new(request);
    loop {
        let read = reader.read_line(&mut line).unwrap_or(0);
        if read == 0 {
            events.finish(false, now_ms(), on_sample);
            break;
        }
        let trimmed = line.trim();
        let now = now_ms();
        if !trimmed.is_empty() && events.accept(trimmed, now, on_sample) {
            break;
        }
        // Otherwise sessions only receive a single final sample when mpv exits.
        events.flush(false, false, now, on_sample);
        // Drain the socket through EOF even if the child has already exited: mpv
        // can queue end-file after the final time-pos notification.
        line.clear();
    }
}

struct VlcEvents {
    source: String,
    fallback_duration_ms: i64,
    matched: bool,
    playing: Option<bool>,
    position_ms: Option<i64>,
    last: Option<ExternalPlaybackSample>,
    playlist_ended: bool,
    interrupted: bool,
    detached: bool,
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = (bytes[index + 1] as char).to_digit(16);
            let low = (bytes[index + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                output.push((high * 16 + low) as u8);
                index += 3;
                continue;
            }
        }
        output.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&output).into_owned()
}

impl VlcEvents {
    fn new(request: &ExternalPlaybackRequest) -> Self {
        let raw = request.source_url.trim();
        let normalized = if let Ok(url) = Url::parse(raw)
            && url.scheme().eq_ignore_ascii_case("file")
            && let Ok(path) = url.to_file_path()
        {
            Url::from_file_path(&path)
                .map(|url| url.to_string())
                .unwrap_or_else(|_| raw.to_string())
        } else {
            raw.to_string()
        };
        let decoded = percent_decode(&normalized.replace('+', "%2B"));
        Self {
            source: decoded,
            fallback_duration_ms: request.duration_ms.unwrap_or(0),
            matched: false,
            playing: None,
            position_ms: None,
            last: None,
            playlist_ended: false,
            interrupted: false,
            detached: false,
        }
    }

    fn log(&mut self, line: &str) {
        if line.ends_with("] main playlist: end of playlist, exiting") {
            self.playlist_ended = true;
        }
        if line.ends_with("] lua interface: Requested shutdown.") || line.contains("] main input error:") {
            self.interrupted = true;
        }
    }

    fn accept(&mut self, raw: &str, on_sample: &mut dyn FnMut(ExternalPlaybackSample)) -> bool {
        if self.detached {
            return false;
        }
        let line = raw.trim_start_matches(['>', ' ']);
        if line.starts_with("( new input: ") {
            self.matched = line == format!("( new input: {} )", self.source);
            if !self.matched {
                self.detached = true;
            }
            self.playing = None;
        } else if line.starts_with("( state ") {
            if line == "( state stopped )" && self.last.is_some() {
                self.detached = true;
            }
            self.playing = if !self.matched {
                None
            } else if line == "( state playing )" {
                Some(true)
            } else if line == "( state paused )" {
                Some(false)
            } else {
                None
            };
            self.matched = false;
            self.position_ms = None;
            return true;
        } else {
            let Some(active) = self.playing else {
                return false;
            };
            let Some(seconds) = line.parse::<i64>().ok() else {
                return false;
            };
            let ms = seconds * 1000;
            let current = match self.position_ms {
                None => {
                    self.position_ms = Some(ms);
                    return false;
                }
                Some(current) => current,
            };
            self.playing = None;
            let duration = if ms > 0 { ms } else { self.fallback_duration_ms };
            if duration > 0 && current >= 0 && (current > 0 || self.last.is_some()) {
                let sample = ExternalPlaybackSample {
                    position_ms: current.min(duration),
                    duration_ms: duration,
                    playing: active,
                    ended: false,
                };
                self.last = Some(sample);
                on_sample(sample);
            }
        }
        false
    }

    fn finish(&mut self, on_sample: &mut dyn FnMut(ExternalPlaybackSample)) {
        let Some(sample) = self.last else {
            return;
        };
        if !self.detached
            && self.playlist_ended
            && !self.interrupted
            && sample.playing
            && sample.duration_ms - sample.position_ms <= 1_000
        {
            on_sample(ExternalPlaybackSample {
                position_ms: sample.duration_ms,
                ended: true,
                ..sample
            });
        }
    }
}

/// `VlcLines`: lines of a player's output or of the VLC telnet console, decoded leniently. A read
/// timeout (the telnet socket polls every 200 ms) keeps the partial line and reads on, and bytes that
/// are not UTF-8 (the telnet `IAC WILL/WONT ECHO` after `Password:`) are replaced instead of ending
/// the reader; before TST-07 either one stopped it, so VLC never reported any progress.
fn spawn_line_reader<R: Read + Send + 'static>(reader: R) -> std::sync::mpsc::Receiver<String> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut line = Vec::new();
        loop {
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) if line.ends_with(b"\n") => {
                    let value = String::from_utf8_lossy(&line)
                        .trim_end_matches(['\r', '\n'])
                        .to_string();
                    if sender.send(value).is_err() {
                        break;
                    }
                    line.clear();
                }
                // End of the stream without a final newline.
                Ok(_) => {
                    let _ = sender.send(String::from_utf8_lossy(&line).trim_end_matches('\r').to_string());
                    break;
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(_) => break,
            }
            if line.len() > 65_536 {
                line.clear();
            }
        }
    });
    receiver
}

fn monitor_vlc(
    request: &ExternalPlaybackRequest,
    monitor: &MonitorConfig,
    child: &mut Child,
    on_sample: &mut dyn FnMut(ExternalPlaybackSample),
) {
    let mut events = VlcEvents::new(request);
    let logs = child.stderr.take().map(spawn_line_reader);
    let mut socket_writer: Option<std::net::TcpStream> = None;
    let replies: Option<std::sync::mpsc::Receiver<String>>;
    let mut console_writer: Option<std::process::ChildStdin> = None;
    if let Some(port) = monitor.vlc_port {
        let deadline = Instant::now() + Duration::from_secs(15);
        let stream = loop {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
            if let Ok(stream) = std::net::TcpStream::connect_timeout(&address, Duration::from_millis(250)) {
                break stream;
            }
            if Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(150));
        };
        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
        if let Some(password) = monitor.vlc_password.as_deref()
            && let Ok(mut auth) = stream.try_clone()
        {
            let _ = writeln!(auth, "{password}");
            let _ = auth.flush();
        }
        let reader = stream.try_clone().ok().map(spawn_line_reader);
        replies = reader;
        socket_writer = Some(stream);
    } else {
        let stdout = child.stdout.take();
        replies = stdout.map(spawn_line_reader);
        console_writer = child.stdin.take();
    }
    let query = b"status\nget_time\nget_length\n";
    let mut pending = false;
    loop {
        let alive = matches!(child.try_wait(), Ok(None));
        if let Some(logs) = logs.as_ref() {
            while let Ok(line) = logs.try_recv() {
                events.log(&line);
            }
        }
        if let Some(replies) = replies.as_ref() {
            while let Ok(line) = replies.try_recv() {
                if events.accept(&line, on_sample) {
                    pending = false;
                }
            }
        }
        if events.detached {
            return;
        }
        if !alive {
            if let Ok(Some(status)) = child.try_wait()
                && status.success()
            {
                events.finish(on_sample);
            }
            return;
        }
        if !pending {
            let wrote = if let Some(writer) = socket_writer.as_mut() {
                writer.write_all(query).and_then(|()| writer.flush())
            } else if let Some(writer) = console_writer.as_mut() {
                writer.write_all(query).and_then(|()| writer.flush())
            } else {
                Ok(())
            };
            if wrote.is_err() && matches!(child.try_wait(), Ok(None)) {
                return;
            }
            pending = true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TST-07: the Streams screen sends no profile id; the session takes the active profile (a
    /// profile 0 row was stored and pushed as another profile's and never reached the active
    /// Continue Watching), and the saved duration fills `durationMs`.
    #[test]
    fn external_request_takes_the_active_profile_and_the_saved_duration() {
        let mut session = WatchProgressPlaybackSession {
            parent_meta_id: "tt1".into(),
            parent_meta_type: "series".into(),
            content_type: "series".into(),
            video_id: "tt1:1:2".into(),
            season_number: Some(1),
            episode_number: Some(2),
            ..Default::default()
        };
        assert_eq!(session.profile_id, 0);
        let mut saved = nuvio_trackers::WatchProgressEntry::new("series", "tt1", "series", "tt1:1:2", "Show");
        saved.season_number = Some(1);
        saved.episode_number = Some(2);
        saved.last_position_ms = 60_000;
        saved.duration_ms = 2_400_000;
        saved.last_updated_epoch_ms = 1;
        let mut duration = None;
        complete_external_request(&mut duration, &mut session, 3, &[saved]);
        assert_eq!(session.profile_id, 3);
        assert_eq!(duration, Some(2_400_000));
        let mut given = Some(5_000);
        complete_external_request(&mut given, &mut session, 2, &[]);
        assert_eq!((session.profile_id, given), (2, Some(5_000)));
    }

    /// TST-07 live check with the real VLC (Windows luacli over telnet): the port's command and
    /// monitor on a local 3-minute clip resumed 10 s before its end, through the tracker, land in
    /// the active profile. Run with `NUVIO_TEST_VLC=<vlc.exe> NUVIO_TEST_CLIP=<clip > 121 s>
    /// cargo test -p nuvio-desktop live_vlc -- --ignored --nocapture`; dummy outputs keep VLC
    /// windowless and silent.
    #[test]
    #[ignore]
    fn live_vlc_monitor_reports_progress_for_the_active_profile() {
        let (Ok(vlc), Ok(clip)) = (std::env::var("NUVIO_TEST_VLC"), std::env::var("NUVIO_TEST_CLIP")) else {
            eprintln!("NUVIO_TEST_VLC / NUVIO_TEST_CLIP not set");
            return;
        };
        let handler = VideoHandler {
            executable: PathBuf::from(vlc),
            name: "VLC".into(),
            arguments: Vec::new(),
        };
        let player = player_from_handler(&handler, host_os(), false).expect("VLC");
        let mut request = request(Url::from_file_path(&clip).unwrap().as_str());
        request.source_headers.clear();
        request.resume_position_ms = 170_000;
        let mut session = WatchProgressPlaybackSession {
            parent_meta_id: "tt1".into(),
            video_id: "tt1".into(),
            content_type: "movie".into(),
            parent_meta_type: "movie".into(),
            ..Default::default()
        };
        complete_external_request(&mut request.duration_ms, &mut session, 4, &[]);
        request.playback_session = Some(session.clone());
        let command = player.command(&request).expect("command");
        let (monitor, extra) = prepare_monitor(player.protocol.as_deref(), true);
        let mut args = extra;
        args.extend([
            "--intf=dummy".to_string(),
            "--vout=dummy".into(),
            "--aout=dummy".into(),
        ]);
        args.extend(command[1..].iter().cloned());
        let mut child = Command::new(&command[0])
            .args(&args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::piped())
            .spawn()
            .expect("VLC starts");
        let samples = RefCell::new(Vec::new());
        monitor_vlc(&request, &monitor, &mut child, &mut |sample| {
            samples.borrow_mut().push((sample, now_ms()))
        });
        let samples = samples.into_inner();
        eprintln!("samples: {samples:?}");
        let mut tracker = ExternalPlaybackTracker::new(samples[0].1);
        let mut events = Vec::new();
        let saves = RefCell::new(Vec::new());
        for (sample, at) in &samples {
            tracker.update(
                *sample,
                *at,
                &mut |value, _| saves.borrow_mut().push((session.profile_id, value.position_ms)),
                &mut |event, value, _| events.push((event, value.position_ms)),
            );
        }
        eprintln!("saves (profile, position): {:?}", saves.borrow());
        eprintln!("events: {events:?}");
        assert!(
            matches!(events.as_slice(), [(TrackerEvent::Start, 170_000..)]),
            "{events:?}"
        );
        let samples: Vec<_> = samples.into_iter().map(|(sample, _)| sample).collect();
        assert!(samples.len() >= 3, "VLC reported progress");
        assert!(
            samples
                .windows(2)
                .all(|pair| pair[1].position_ms >= pair[0].position_ms)
        );
        assert_eq!(samples[0].duration_ms, 180_000);
        assert!(
            samples.last().unwrap().ended,
            "the end of the playlist completes the item"
        );
        assert!(saves.borrow().iter().all(|(profile, _)| *profile == 4));
        assert!(!saves.borrow().is_empty());
    }

    /// SEC-05: a `file://host/…` URL never reaches `to_file_path` / `is_file`.
    #[test]
    fn local_path_refuses_network_shares() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let local = Url::from_file_path(&manifest).unwrap().to_string();
        assert_eq!(local_path(&local), Some(manifest.display().to_string()));
        for url in [
            "file://attacker.example/share/movie.mkv",
            "file:////attacker.example/share/movie.mkv",
            "file:///%5C%5Cattacker.example/share/movie.mkv",
            "file://192.168.1.5/share/movie.mkv",
        ] {
            assert_eq!(local_path(url), None, "{url}");
        }
    }

    /// Fix review RSEC-01: a download in a redirected app data directory reaches the external
    /// player as its UNC path; another share does not reach the file check. Fake file check only.
    #[cfg(windows)]
    #[test]
    fn local_path_opens_downloads_in_a_redirected_app_data_directory() {
        let roots = vec![r"\\fileserver\profiles$\someone\AppData\Roaming\Kovelyx-Essai".to_owned()];
        assert_eq!(
            local_path_in(
                "file://fileserver/profiles$/someone/AppData/Roaming/Kovelyx-Essai/downloads/Movie%20(2024).mkv",
                &roots,
                |_| true,
            )
            .as_deref(),
            Some(r"\\fileserver\profiles$\someone\AppData\Roaming\Kovelyx-Essai\downloads\Movie (2024).mkv")
        );
        assert_eq!(
            local_path_in("file://fileserver/other$/x.mkv", &roots, |_| panic!(
                "file check reached"
            )),
            None
        );
    }

    fn request(source_url: &str) -> ExternalPlaybackRequest {
        ExternalPlaybackRequest {
            source_url: source_url.to_string(),
            title: "Episode & credits".into(),
            stream_title: None,
            source_headers: HashMap::from([
                ("user-agent".to_string(), "Playback test".to_string()),
                ("Referer".to_string(), "https://example.invalid/".to_string()),
            ]),
            resume_position_ms: 12_500,
            subtitles: None,
            season: Some(1),
            episode: Some(2),
            episode_title: None,
            skip_segments_json: None,
            content_end_seconds: None,
            duration_ms: None,
            playback_session: None,
            force_external: false,
            behavior_hints: None,
        }
    }

    fn player(id: &str) -> InstalledPlayer {
        let headers = supported_headers(Some(id));
        InstalledPlayer {
            app: ExternalPlayerApp {
                id: id.to_string(),
                name: id.to_string(),
                supports_playback_options: !headers.is_empty(),
                supported_headers: headers,
            },
            executable: PathBuf::from(id),
            arguments: Vec::new(),
            protocol: Some(id.to_string()),
            os: DesktopOs::Linux,
        }
    }

    #[test]
    fn mpv_receives_resume_title_headers_and_trailing_separator() {
        let command = player("mpv")
            .command(&request("https://example.invalid/video.mp4"))
            .unwrap();
        assert!(command.contains(&"--start=12.5".to_string()));
        assert!(command.contains(&"--force-media-title=Episode & credits - S01E02".to_string()));
        assert!(command.contains(&"--user-agent=Playback test".to_string()));
        assert!(command.contains(&"--referrer=https://example.invalid/".to_string()));
        assert_eq!(command[command.len() - 2], "--");
        assert_eq!(command.last().unwrap(), "https://example.invalid/video.mp4");
    }

    /// Upstream passes only the stream's own `User-Agent` to an external player
    /// (`ExternalPlayerPlatform.desktop.kt:119`, `DesktopPlaybackUserAgent.userAgent(headers)`);
    /// the default browser user agent (`withDefaultUserAgent`) is for the built-in player only
    /// (`NativePlayerController.kt:184`). No player gets a user agent the stream did not send.
    #[test]
    fn external_players_get_only_the_stream_user_agent_as_upstream() {
        let mut bare = request("https://example.invalid/video.mp4");
        bare.source_headers.clear();
        for id in ["mpv", "iina", "vlc"] {
            let command = player(id).command(&bare).unwrap();
            assert!(
                !command.iter().any(|argument| argument.contains("user-agent")),
                "{id}: {command:?}"
            );
        }
        let command = player("mpc-hc").command(&bare).unwrap();
        assert_eq!(
            command,
            vec![
                "mpc-hc".to_string(),
                "https://example.invalid/video.mp4".to_string()
            ]
        );

        let mut with_agent = bare.clone();
        with_agent
            .source_headers
            .insert("User-Agent".into(), "  Stream agent/2  ".into());
        let mpv = player("mpv").command(&with_agent).unwrap();
        assert!(
            mpv.contains(&"--user-agent=Stream agent/2".to_string()),
            "{mpv:?}"
        );
        let iina = player("iina").command(&with_agent).unwrap();
        assert!(
            iina.contains(&"--mpv-user-agent=Stream agent/2".to_string()),
            "{iina:?}"
        );
        let vlc = player("vlc").command(&with_agent).unwrap();
        assert_eq!(vlc.last().unwrap(), ":http-user-agent=Stream agent/2");
        // A player without playback options refuses a stream that needs headers, as upstream.
        assert_eq!(player("mpc-hc").command(&with_agent), None);
    }

    #[test]
    fn vlc_uses_per_item_user_agent_and_mac_instance_flags() {
        let mut player = player("vlc");
        player.os = DesktopOs::Windows;
        let command = player
            .command(&request("https://example.invalid/video.mp4"))
            .unwrap();
        assert!(command.contains(&"--no-one-instance".to_string()));
        assert!(command.contains(&"--play-and-exit".to_string()));
        assert!(command.contains(&"--meta-title=Episode & credits - S01E02".to_string()));
        assert!(command.contains(&"--start-time=12.5".to_string()));
        assert!(command.contains(&"--http-referrer=https://example.invalid/".to_string()));
        assert_eq!(command.last().unwrap(), ":http-user-agent=Playback test");
        player.os = DesktopOs::MacOs;
        let command = player
            .command(&request("https://example.invalid/video.mp4"))
            .unwrap();
        assert!(!command.contains(&"--no-one-instance".to_string()));
    }

    #[test]
    fn iina_uses_its_cli_prefix_and_escaped_subtitle_paths() {
        let dir = std::env::temp_dir().join(format!("nuvio-ext-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let subtitle = dir.join("a b.srt");
        std::fs::write(&subtitle, "1\n00:00:00,000 --> 00:00:01,000\nhi\n").unwrap();
        let mut req = request("https://example.invalid/video.mp4");
        req.subtitles = Some(vec![SubtitleInput {
            url: Url::from_file_path(&subtitle).unwrap().to_string(),
            name: "a".into(),
            lang: "en".into(),
        }]);
        let command = player("iina").command(&req).unwrap();
        assert!(command.contains(&"--no-stdin".to_string()));
        assert!(command.contains(&"--keep-running".to_string()));
        assert!(command.contains(&"--mpv-resume-playback=no".to_string()));
        assert!(command.contains(&"--mpv-start=12.5".to_string()));
        assert!(command.iter().any(|arg| arg.starts_with("--mpv-sub-files=")));
        assert!(!command.contains(&"--".to_string()));
        assert_eq!(command.last().unwrap(), "https://example.invalid/video.mp4");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// TST-09: how forwarded subtitles reach each player (`ExternalPlayerPlatform.desktop.kt:125-161`):
    /// only local files, each once; mpv gets one `--sub-file=` per file before `--`, IINA one
    /// `--mpv-sub-files=` list with `:` escaped, VLC only the first as `--sub-file=`, and a player
    /// without playback options (MPC-HC, PotPlayer, WMP…) gets only the media.
    #[test]
    fn forwarded_subtitles_reach_each_player_as_upstream() {
        let dir = temp_dir("forward");
        let files: Vec<PathBuf> = ["en.srt", "pt:br.vtt", "fr.ass"]
            .iter()
            .map(|name| dir.join(name.replace(':', "_")))
            .collect();
        for file in &files {
            std::fs::write(file, "1\n00:00:00,000 --> 00:00:01,000\nhi\n").unwrap();
        }
        let local = |path: &Path| SubtitleInput {
            url: Url::from_file_path(path).unwrap().to_string(),
            name: "n".into(),
            lang: "en".into(),
        };
        let mut req = request("https://example.invalid/video.mp4");
        req.subtitles = Some(vec![
            local(&files[0]),
            SubtitleInput {
                url: "https://example.invalid/remote.srt".into(),
                name: "r".into(),
                lang: "en".into(),
            },
            local(&files[1]),
            local(&files[0]),
            local(&files[2]),
        ]);
        let paths: Vec<String> = files.iter().map(|file| file.display().to_string()).collect();

        let mpv = player("mpv").command(&req).unwrap();
        let subs: Vec<&String> = mpv.iter().filter(|arg| arg.starts_with("--sub-file=")).collect();
        assert_eq!(
            subs,
            paths
                .iter()
                .map(|path| format!("--sub-file={path}"))
                .collect::<Vec<_>>()
                .iter()
                .collect::<Vec<_>>()
        );
        let separator = mpv.iter().position(|arg| arg == "--").unwrap();
        assert!(mpv.iter().position(|arg| arg.starts_with("--sub-file=")).unwrap() < separator);

        let iina = player("iina").command(&req).unwrap();
        let list = paths
            .iter()
            .map(|path| path.replace(':', "\\:"))
            .collect::<Vec<_>>()
            .join(":");
        assert!(iina.contains(&format!("--mpv-sub-files={list}")));
        assert!(!iina.iter().any(|arg| arg.starts_with("--sub-file=")));

        let vlc = player("vlc").command(&req).unwrap();
        assert_eq!(
            vlc.iter()
                .filter(|arg| arg.starts_with("--sub-file="))
                .collect::<Vec<_>>(),
            vec![&format!("--sub-file={}", paths[0])]
        );

        let mut basic = player("basic");
        basic.protocol = None;
        basic.executable = PathBuf::from("C:/Players/mpc-hc64.exe");
        basic.arguments = vec!["/play".into()];
        assert!(!basic.app.supports_playback_options);
        // A basic player cannot take the stream's headers, so the stream must have none.
        req.source_headers.clear();
        assert_eq!(
            basic.command(&req).unwrap(),
            vec![
                "C:/Players/mpc-hc64.exe",
                "/play",
                "https://example.invalid/video.mp4"
            ]
        );
        assert!(!forwards_subtitles(true, &basic));
        assert!(forwards_subtitles(true, &player("vlc")));
        assert!(!forwards_subtitles(false, &player("mpv")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unplayable_schemes_and_unsafe_headers_do_not_launch() {
        for id in ["mpv", "vlc", "iina"] {
            let player = player(id);
            for source in [
                "",
                "--version",
                "javascript:void(0)",
                "http:///missing-host",
                "magnet:?xt=abc",
            ] {
                assert!(player.command(&request(source)).is_none(), "{id} {source}");
            }
            let mut bad = request("https://example.invalid/video.mp4");
            bad.source_headers = HashMap::from([("User-Agent".into(), "invalid\r\nvalue".into())]);
            assert!(player.command(&bad).is_none());
            bad.source_headers =
                HashMap::from([("Origin".into(), "https://example.invalid,Extra: x".into())]);
            assert!(player.command(&bad).is_none());
            bad.source_headers = HashMap::from([("Authorization".into(), "private".into())]);
            assert!(player.command(&bad).is_none());
        }
    }

    fn write_silent_wav(path: &Path, samples: u32) {
        let mut bytes = Vec::new();
        let sample_rate: u32 = 8000;
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + samples * 2).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&(samples * 2).to_le_bytes());
        bytes.resize(bytes.len() + (samples * 2) as usize, 0);
        std::fs::write(path, bytes).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_detects_video_desktop_entries_but_not_hidden_handlers() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("test player");
        make_executable(&binary);
        let entry = dir.path().join("player.desktop");
        for hidden in [false, true] {
            std::fs::write(
                &entry,
                format!(
                    "[Desktop Entry]\nType=Application\nName=Test Player\nExec=\"{}\" %U\nCategories=AudioVideo;Player;\nMimeType=video/mp4;\nNoDisplay={hidden}\n",
                    binary.display()
                ),
            ).unwrap();
            let app = gio_unix::DesktopAppInfo::from_filename(&entry).unwrap();
            let handler = linux_desktop_handler(&app, "");
            if hidden {
                assert!(handler.is_none());
            } else {
                let handler = handler.expect("visible video player");
                assert_eq!(handler.name, "Test Player");
                assert_eq!(handler.executable, binary);
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_mpv_socket_is_private_and_cleaned_even_before_spawn() {
        use std::os::unix::fs::PermissionsExt;

        let (monitor, args) = prepare_monitor(Some("mpv"), true);
        let endpoint = PathBuf::from(monitor.endpoint.as_ref().unwrap());
        let dir = endpoint.parent().unwrap();
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        assert!(args.contains(&format!("--input-ipc-server={}", endpoint.display())));
        std::fs::write(&endpoint, b"placeholder").unwrap();
        drop(monitor);
        assert!(!dir.exists());
        let (monitor, args) = prepare_monitor(Some("mpv"), false);
        assert!(monitor.endpoint.is_none());
        assert!(args.is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires mpv on PATH; plays a generated clip with null outputs"]
    fn linux_live_mpv_reports_playback_and_eof_over_unix_ipc() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("local + silence.wav");
        write_silent_wav(&wav, 16_000);
        let mut req = request(Url::from_file_path(&wav).unwrap().as_str());
        req.source_headers.clear();
        req.resume_position_ms = 0;
        let command = player("mpv").command(&req).expect("mpv command");
        assert_eq!(command.last().unwrap(), wav.to_str().unwrap());
        let (monitor, extra_args) = prepare_monitor(Some("mpv"), true);
        let mut child = Command::new(&command[0])
            .args(["--no-config", "--ao=null", "--vo=null"])
            .args(extra_args)
            .args(&command[1..])
            .stdin(Stdio::null())
            .spawn()
            .expect("spawn mpv");
        let mut samples = Vec::new();
        monitor_mpv(
            &req,
            monitor.endpoint.as_deref().unwrap(),
            &mut child,
            &mut |sample| samples.push(sample),
        );
        assert!(child.wait().unwrap().success());
        assert!(
            samples
                .iter()
                .any(|sample| sample.playing && !sample.ended && sample.position_ms > 0)
        );
        assert!(
            samples
                .last()
                .is_some_and(|sample| sample.ended && sample.duration_ms == 2_000)
        );
    }

    #[test]
    #[ignore = "launches the locally installed VLC with a temporary local WAV file"]
    fn live_vlc_opens_local_file_and_exits() {
        let os = host_os();
        let env: HashMap<String, String> = std::env::vars().collect();
        let home = env
            .get("USERPROFILE")
            .or_else(|| env.get("HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let players = detect_installed_players_in(os, &env, &home, &[]);
        let Some(vlc) = players.iter().find(|player| player.app.id == "vlc").cloned() else {
            eprintln!("VLC not installed; skipping live local-file launch test");
            return;
        };
        let dir = std::env::temp_dir().join(format!("nuvio-vlc-live-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("local-silence.wav");
        write_silent_wav(&wav, 4_000);
        let source = Url::from_file_path(&wav).unwrap().to_string();
        let mut req = request(&source);
        req.title = "Local test clip".into();
        req.source_headers.clear();
        req.resume_position_ms = 0;
        req.season = None;
        req.episode = None;
        let command = vlc.command(&req).expect("VLC command");
        let mut child = Command::new(&command[0])
            .args(&command[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn VLC");
        let deadline = Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Ok(Some(status)) = child.try_wait() {
                break Some(status);
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let _ = std::fs::remove_dir_all(&dir);
        let status = status.expect("VLC should exit after playing the local clip");
        eprintln!("VLC local-file launch exited with {status}");
        assert!(status.success(), "VLC exited with {status}");
    }

    #[test]
    fn only_executable_players_are_offered_from_known_locations() {
        let home = std::env::temp_dir().join(format!("nuvio-ext-detect-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&home).unwrap();
        let env = HashMap::from([
            ("ProgramFiles".to_string(), home.display().to_string()),
            ("PATH".to_string(), home.join("Tools").display().to_string()),
        ]);
        assert!(detect_installed_players_in(DesktopOs::Windows, &env, &home, &[]).is_empty());
        let vlc = home.join("VideoLAN/VLC/vlc.exe");
        let mpv = home.join("Tools/mpv.exe");
        for file in [&vlc, &mpv] {
            make_executable(file);
        }
        let players = detect_installed_players_in(DesktopOs::Windows, &env, &home, &[]);
        assert_eq!(
            players.iter().map(|p| p.app.name.as_str()).collect::<Vec<_>>(),
            vec!["mpv", "VLC"]
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn app_accepts_only_supported_sanitized_headers() {
        let mpv = player("mpv").app;
        assert!(mpv.accepts_headers(&HashMap::new()));
        assert!(mpv.accepts_headers(&HashMap::from([("user-agent".into(), "ok".into())])));
        assert!(!mpv.accepts_headers(&HashMap::from([("Authorization".into(), "secret".into())])));
        let vlc = player("vlc").app;
        assert!(!vlc.accepts_headers(&HashMap::from([("origin".into(), "https://a".into())])));
        assert!(vlc.accepts_headers(&HashMap::from([("referer".into(), "https://a".into())])));
    }

    // `PlayerScreenRuntimeUi.kt:481,1644-1651`: `showExternalPlayer` requires an installed
    // external player whose supported headers accept the stream, not the
    // `desktop_external_player_enabled` always-open setting.
    #[test]
    fn external_button_shows_with_installed_player_and_ignores_enabled_setting() {
        let players = vec![player("mpv")];
        let headers = HashMap::new();
        let eligible = ExternalPlayerEligibility {
            feature_supported: true,
            ..ExternalPlayerEligibility::default()
        };
        assert!(eligible.allows(&players, None, &headers));
        // Selected id missing from installed players falls back to the first installed.
        assert!(eligible.allows(&players, Some("vlc"), &headers));
        assert!(!eligible.allows(&[], None, &headers));
        assert!(!eligible.allows(
            &players,
            None,
            &HashMap::from([("Authorization".into(), "secret".into())]),
        ));
        assert!(
            !ExternalPlayerEligibility {
                feature_supported: false,
                ..eligible
            }
            .allows(&players, None, &headers)
        );
    }

    #[test]
    fn external_button_hides_for_torrent_server_clear_keys_audio_party_and_target() {
        let players = vec![player("mpv")];
        let headers = HashMap::new();
        let base = ExternalPlayerEligibility {
            feature_supported: true,
            ..ExternalPlayerEligibility::default()
        };
        for (name, eligible) in [
            (
                "party synced",
                ExternalPlayerEligibility {
                    party_synced: true,
                    ..base
                },
            ),
            (
                "torrent",
                ExternalPlayerEligibility {
                    torrent: true,
                    ..base
                },
            ),
            (
                "server source",
                ExternalPlayerEligibility {
                    server_source: true,
                    ..base
                },
            ),
            (
                "clearKeys",
                ExternalPlayerEligibility {
                    clear_keys: true,
                    ..base
                },
            ),
            (
                "separate audio",
                ExternalPlayerEligibility {
                    audio_url: true,
                    ..base
                },
            ),
            (
                "server target",
                ExternalPlayerEligibility {
                    server_target: true,
                    ..base
                },
            ),
        ] {
            assert!(
                !eligible.allows(&players, None, &headers),
                "{name} must hide the external-player button"
            );
        }
    }

    #[test]
    fn request_eligibility_matches_can_open_external_player_guards() {
        let players = vec![player("mpv")];
        let headers = HashMap::new();
        let parse = |json: &str| serde_json::from_str::<crate::player_host::PlayerOpenRequest>(json).unwrap();
        let normal = parse(r#"{"source":"https://example.invalid/video.mp4"}"#);
        assert!(request_eligibility(&normal, false).allows(&players, None, &headers));
        assert!(!request_eligibility(&normal, true).allows(&players, None, &headers));

        let torrent = parse(
            r#"{"source":"torrent://0123456789abcdef0123456789abcdef01234567","torrent":{"infoHash":"0123456789abcdef0123456789abcdef01234567","fileIdx":0,"filename":"x.mkv","trackers":[]}}"#,
        );
        assert!(!request_eligibility(&torrent, false).allows(&players, None, &headers));

        let server_stream =
            parse(r#"{"source":"https://example.invalid/video.mp4","stream":{"addonId":"server:c1"}}"#);
        assert!(!request_eligibility(&server_stream, false).allows(&players, None, &headers));

        let server_progress = parse(
            r#"{"source":"https://example.invalid/video.mp4","progress":{"profileId":0,"contentType":"movie","parentMetaId":"srv1:c1:i1","parentMetaType":"movie","videoId":"v1","title":"Movie","providerAddonId":"server:c1"}}"#,
        );
        assert!(!request_eligibility(&server_progress, false).allows(&players, None, &headers));

        let clear_keys = parse(
            r#"{"source":"https://example.invalid/video.mp4","stream":{"behaviorHints":{"notWebReady":false,"clearKeys":"kid:key"}}}"#,
        );
        assert!(!request_eligibility(&clear_keys, false).allows(&players, None, &headers));

        let audio = parse(
            r#"{"source":"https://example.invalid/video.mp4","sourceAudioUrl":"https://example.invalid/audio.m4a"}"#,
        );
        assert!(!request_eligibility(&audio, false).allows(&players, None, &headers));
        let blank_audio = parse(r#"{"source":"https://example.invalid/video.mp4","sourceAudioUrl":"   "}"#);
        assert!(request_eligibility(&blank_audio, false).allows(&players, None, &headers));

        let server_target = parse(
            r#"{"source":"https://example.invalid/video.mp4","stream":{"serverTarget":{"item":{"connectionId":"c1","itemId":"i1"}}}}"#,
        );
        assert!(!request_eligibility(&server_target, false).allows(&players, None, &headers));
    }

    #[test]
    fn tracker_ignores_placeholder_duration_and_saves_progress() {
        let mut tracker = ExternalPlaybackTracker::new(0);
        let mut saves = Vec::new();
        let mut events = Vec::new();
        tracker.update(
            ExternalPlaybackSample {
                position_ms: 500,
                duration_ms: 60_000,
                playing: true,
                ended: false,
            },
            100,
            &mut |s, sync| saves.push((s, sync)),
            &mut |e, _, _| events.push(e),
        );
        assert!(saves.is_empty());
        assert!(events.is_empty());
        tracker.update(
            ExternalPlaybackSample {
                position_ms: 600,
                duration_ms: 3_600_000,
                playing: true,
                ended: false,
            },
            1000,
            &mut |s, sync| saves.push((s, sync)),
            &mut |e, _, _| events.push(e),
        );
        tracker.update(
            ExternalPlaybackSample {
                position_ms: 1_000,
                duration_ms: 3_600_000,
                playing: true,
                ended: false,
            },
            2000,
            &mut |s, sync| saves.push((s, sync)),
            &mut |e, _, _| events.push(e),
        );
        assert_eq!(saves.len(), 1);
        // Upstream stores the first sample; here the position has to move on first (REV-06).
        assert_eq!(saves[0].0.position_ms, 1_000);
        assert!(!saves[0].1);
        tracker.update(
            ExternalPlaybackSample {
                position_ms: 1_100,
                duration_ms: 3_600_000,
                playing: false,
                ended: false,
            },
            3000,
            &mut |s, sync| saves.push((s, sync)),
            &mut |e, _, _| events.push(e),
        );
        assert!(events.contains(&TrackerEvent::Pause));
        assert!(saves.iter().any(|(_, sync)| *sync));
        // Upstream ends here from 1.1 s; an end counts only near the last position seen (REV-05).
        tracker.update(
            ExternalPlaybackSample {
                position_ms: 3_598_000,
                duration_ms: 3_600_000,
                playing: true,
                ended: false,
            },
            3500,
            &mut |s, sync| saves.push((s, sync)),
            &mut |e, _, _| events.push(e),
        );
        tracker.update(
            ExternalPlaybackSample {
                position_ms: 3_600_000,
                duration_ms: 3_600_000,
                playing: true,
                ended: true,
            },
            4000,
            &mut |s, sync| saves.push((s, sync)),
            &mut |e, _, _| events.push(e),
        );
        let result = tracker.finish().unwrap();
        assert_eq!(result.position_ms, 3_600_000);
        assert_eq!(result.duration_ms, 3_600_000);
        assert!(!result.ended_by_user);
        let mut early = ExternalPlaybackTracker::new(0);
        early.update(
            ExternalPlaybackSample {
                position_ms: 30_000,
                duration_ms: 3_600_000,
                playing: true,
                ended: false,
            },
            1000,
            &mut |_, _| {},
            &mut |_, _, _| {},
        );
        let early_result = early.finish().unwrap();
        assert_eq!(early_result.position_ms, 30_000);
        assert!(early_result.ended_by_user);
    }

    /// The result of a 10 minute playback after `(position, playing, ended, now)` samples.
    fn external_result(samples: &[(i64, bool, bool, i64)]) -> ExternalPlaybackResult {
        let mut tracker = ExternalPlaybackTracker::new(0);
        for (position_ms, playing, ended, now_ms) in samples {
            tracker.update(
                ExternalPlaybackSample {
                    position_ms: *position_ms,
                    duration_ms: 600_000,
                    playing: *playing,
                    ended: *ended,
                },
                *now_ms,
                &mut |_, _| {},
                &mut |_, _, _| {},
            );
        }
        tracker.finish().unwrap()
    }

    /// REV-01: a stream that breaks also "ends" for the player, which can report the end with or
    /// without a position. Only an end near the last position seen finishes the item.
    #[test]
    fn an_end_away_from_the_last_position_is_a_stop_there() {
        let finish = |last_ms: i64, end: Option<i64>| {
            let mut samples = vec![
                (last_ms - 1_000, true, false, 1_000),
                (last_ms, true, false, 2_000),
            ];
            samples.extend(end.map(|position_ms| (position_ms, false, true, 3_000)));
            external_result(&samples)
        };
        for reported in [0, 210_500, 600_000] {
            let broken = finish(210_000, Some(reported));
            assert!(broken.ended_by_user && broken.has_played, "{broken:?}");
            assert_eq!(broken.position_ms, 210_000);
        }
        for (last, reported) in [(598_000, 0), (520_000, 600_000), (598_000, 600_000)] {
            let ended = finish(last, Some(reported));
            assert!(!ended.ended_by_user, "{ended:?}");
            assert_eq!(ended.position_ms, 600_000);
        }
        assert!(finish(598_000, None).ended_by_user);
    }

    /// REV-05: after a seek onto a dead link the player gives the duration as its position, with the
    /// end or just before it. However often the user skips ahead, the item is where it last played.
    #[test]
    fn a_seek_that_never_lands_reaches_nothing() {
        let playing = [(119_000, true, false, 1_000), (120_000, true, false, 2_000)];
        let sought = |position_ms| (position_ms, true, false, 2_500);
        let claimed = (600_000, true, false, 2_600);
        let end = |now_ms| (600_000, true, true, now_ms);
        for after in [
            vec![end(2_700)],
            vec![claimed, end(2_700)],
            vec![claimed, (600_000, true, false, 3_200), end(3_300)],
            // The user closes the player before it says so.
            vec![claimed],
            vec![sought(300_000), end(2_700)],
            vec![sought(510_000), (570_000, true, false, 2_900), end(3_000)],
            // An empty answer: the end comes after a long silence.
            vec![sought(570_000), (600_000, true, false, 28_500), end(28_600)],
        ] {
            let result = external_result(&[playing.as_slice(), &after].concat());
            assert!(result.ended_by_user && result.has_played, "{after:?}: {result:?}");
            assert_eq!(result.position_ms, 120_000, "{after:?}");
        }
        let back = external_result(&[playing.as_slice(), &[sought(60_000), end(2_700)]].concat());
        assert!(back.ended_by_user);
        assert_eq!(back.position_ms, 60_000);
        // Near the end the item is over, whether the seek had time to play or not.
        for landed in [
            vec![
                (590_000, true, false, 2_500),
                (591_000, true, false, 3_500),
                end(12_500),
            ],
            vec![sought(597_000), end(5_500)],
        ] {
            assert!(!external_result(&[playing.as_slice(), &landed].concat()).ended_by_user);
        }
        // Closed at the target of a seek, nothing says that the player got there; once it moved on, it did.
        let closed = external_result(&[playing.as_slice(), &[sought(570_000)]].concat());
        assert_eq!(closed.position_ms, 120_000);
        let landed = [sought(570_000), (570_400, true, false, 3_000)];
        let closed = external_result(&[playing.as_slice(), &landed].concat());
        assert_eq!(closed.position_ms, 570_400);
    }

    /// REV-05: on a link that stops sending bytes the player stands at the target of a seek. Nothing is
    /// told or stored from there, or the episode would pass for watched.
    #[test]
    fn a_seek_onto_a_dead_link_is_not_stored() {
        let playing = [(9_400, true, 0), (10_400, true, 1_000)];
        let stalled = (1..60).map(|second| (568_000, true, 1_000 + second * 1_000));
        let mut samples: Vec<_> = playing.into_iter().chain(stalled).collect();
        let (events, synced) = external_events(&samples);
        assert_eq!(events, [(TrackerEvent::Start, 10_400)]);
        assert!(synced.is_empty(), "{synced:?}");
        // Paused there, the playback is where it last played; going on takes a position that moves.
        samples.extend([(568_000, false, 61_000), (568_000, true, 62_000)]);
        let (events, synced) = external_events(&samples);
        assert_eq!(
            events,
            [(TrackerEvent::Start, 10_400), (TrackerEvent::Pause, 10_400)]
        );
        assert_eq!(synced, [10_400]);
        samples.push((568_500, true, 62_500));
        let (events, _) = external_events(&samples);
        assert_eq!(events.last(), Some(&(TrackerEvent::Start, 568_500)));
    }

    /// The events and the synced saves of a 10 minute playback.
    fn external_events(samples: &[(i64, bool, i64)]) -> (Vec<(TrackerEvent, i64)>, Vec<i64>) {
        let mut tracker = ExternalPlaybackTracker::new(0);
        let (mut events, mut synced) = (Vec::new(), Vec::new());
        for (position_ms, playing, now_ms) in samples {
            tracker.update(
                ExternalPlaybackSample {
                    position_ms: *position_ms,
                    duration_ms: 600_000,
                    playing: *playing,
                    ended: false,
                },
                *now_ms,
                &mut |sample, sync_remote| synced.extend(sync_remote.then_some(sample.position_ms)),
                &mut |event, sample, seek| {
                    assert_eq!(seek, event.addon_action().is_none(), "add-ons hear all but seeks");
                    events.push((event, sample.position_ms));
                },
            );
        }
        (events, synced)
    }

    /// REV-06: the trackers and the add-ons hear of the playback when it begins, not after a pause.
    /// The order is that of `DesktopExternalProgressTest`.
    #[test]
    fn a_playback_starts_pauses_and_goes_on() {
        use TrackerEvent::{Pause, SeekStart, SeekStop, Start};
        let (events, synced) = external_events(&[
            (60_000, true, 0),
            (61_000, true, 1_000),
            (62_000, true, 2_000),
            (62_500, false, 2_500),
            (62_500, false, 3_500),
            (62_500, true, 4_000),
            (63_000, true, 4_500),
            (200_000, true, 5_000),
            (240_000, true, 5_500),
            (241_000, true, 6_500),
        ]);
        let expected = [
            (Start, 61_000),
            (Pause, 62_500),
            (Start, 62_500),
            (SeekStop, 241_000),
            (SeekStart, 241_000),
        ];
        assert_eq!(events, expected);
        assert_eq!(synced, [62_500, 241_000]);

        // Paused before the second look at the position: it did play.
        let (events, _) = external_events(&[(60_000, true, 0), (60_400, false, 400)]);
        assert_eq!(events, [(Start, 60_000), (Pause, 60_400)]);
    }

    /// REV-06: a source that gives nothing is not being watched, whatever the user does with it.
    #[test]
    fn a_playback_that_never_moves_sends_nothing() {
        let (events, synced) = external_events(&[
            (540_000, true, 0),
            (540_000, true, 1_000),
            (540_000, false, 2_000),
            (540_000, true, 3_000),
            (120_000, true, 4_000),
            (120_000, true, 5_000),
        ]);
        assert!(events.is_empty() && synced.is_empty(), "{events:?} {synced:?}");
    }

    /// REV-06: a look at the last minutes is no watch: `shouldUpdateTrackingScrobbleAfterSeek`.
    #[test]
    fn a_seek_restarts_the_session_only_between_1_and_80_percent() {
        let seeks = |playing: bool, target: i64| {
            let mut samples = vec![(60_000, true, 0), (61_000, true, 1_000)];
            if !playing {
                samples.push((61_000, false, 1_500));
            }
            // The second look finds it where the seek went: a paused player is there only once it plays.
            let landed = target + if playing { 1_000 } else { 0 };
            samples.extend([(target, playing, 2_000), (landed, playing, 3_000)]);
            let (events, synced) = external_events(&samples);
            let stored = if playing { landed } else { 61_000 };
            assert_eq!(synced.last(), Some(&stored), "{target}, playing {playing}");
            events
                .iter()
                .filter(|(event, _)| event.addon_action().is_none())
                .count()
        };
        assert_eq!(seeks(true, 300_000), 2);
        for target in [3_000, 480_000, 582_000] {
            assert_eq!(seeks(true, target), 0, "{target}");
        }
        for target in [3_000, 300_000, 582_000] {
            assert_eq!(seeks(false, target), 0, "{target} paused");
        }
    }

    /// REV-05: a resume whose source gives nothing never moves on.
    #[test]
    fn a_resume_that_never_plays_was_not_watched() {
        for samples in [
            vec![(570_000, true, false, 1_000), (600_000, true, true, 1_500)],
            vec![(570_000, true, false, 1_000), (570_000, true, false, 2_000)],
            vec![(600_000, true, true, 1_000)],
        ] {
            let result = external_result(&samples);
            assert!(
                result.ended_by_user && !result.has_played,
                "{samples:?}: {result:?}"
            );
        }
    }

    #[derive(Default)]
    struct FakeRegistry {
        values: HashMap<(String, String), String>,
        value_names: HashMap<String, Vec<String>>,
        subkeys: HashMap<String, Vec<String>>,
    }

    impl RegistryReader for FakeRegistry {
        fn read(&self, path: &str, name: &str) -> Option<String> {
            self.values.get(&(path.to_string(), name.to_string())).cloned()
        }

        fn names(&self, path: &str, subkeys: bool) -> Vec<String> {
            if subkeys {
                self.subkeys.get(path).cloned().unwrap_or_default()
            } else {
                self.value_names.get(path).cloned().unwrap_or_default()
            }
        }
    }

    fn make_executable(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, b"stub").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = std::fs::metadata(path).unwrap().permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(path, permissions).unwrap();
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nuvio-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn windows_registry_detection_matches_upstream_selection_and_filters() {
        let dir = temp_dir("winreg");
        let player_exe = dir.join("GoodPlayer.exe");
        let second_exe = dir.join("SecondPlayer.exe");
        let browser_exe = dir.join("browser.exe");
        let shell_exe = dir.join("cmd.exe");
        for exe in [&player_exe, &second_exe, &browser_exe, &shell_exe] {
            make_executable(exe);
        }
        let command = |exe: &Path, extra: &str| format!("\"{}\" {} \"%1\"", exe.display(), extra);
        let mut classes = FakeRegistry::default();
        let mut user = FakeRegistry::default();
        let mut machine = FakeRegistry::default();
        let put = |registry: &mut FakeRegistry, path: &str, name: &str, value: &str| {
            registry
                .values
                .insert((path.to_string(), name.to_string()), value.to_string());
        };
        // RegisteredApplications under HKCU.
        user.value_names.insert(
            "Software\\RegisteredApplications".into(),
            vec!["GoodPlayer".into()],
        );
        put(
            &mut user,
            "Software\\RegisteredApplications",
            "GoodPlayer",
            "Software\\Clients\\Media\\GoodPlayer\\Capabilities",
        );
        put(
            &mut user,
            "Software\\Clients\\Media\\GoodPlayer\\Capabilities\\FileAssociations",
            ".mp4",
            "GoodPlayer.mp4",
        );
        put(
            &mut classes,
            "GoodPlayer.mp4\\shell\\open\\command",
            "",
            &command(&player_exe, "--flag"),
        );
        // Clients\Media subkey under HKLM, duplicate exe with an unrelated label.
        machine
            .subkeys
            .insert("Software\\Clients\\Media".into(), vec!["Second".into()]);
        put(
            &mut machine,
            "Software\\Clients\\Media\\Second\\Capabilities\\FileAssociations",
            ".mkv",
            "Second.mkv",
        );
        put(
            &mut classes,
            "Second.mkv\\shell\\open\\command",
            "",
            &command(&player_exe, ""),
        );
        // UserChoice and extension default/open-with ProgIds.
        put(
            &mut user,
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.avi\\UserChoice",
            "ProgId",
            "Second.mkv",
        );
        put(&mut classes, ".mov", "", "Ext.mov");
        put(
            &mut classes,
            "Ext.mov\\shell\\open\\command",
            "",
            &command(&second_exe, ""),
        );
        classes.value_names.insert(
            ".webm\\OpenWithProgids".into(),
            vec!["Browser.webm".into(), "Shell.webm".into()],
        );
        put(
            &mut classes,
            "Browser.webm\\shell\\open\\command",
            "",
            &command(&browser_exe, ""),
        );
        put(
            &mut classes,
            "Shell.webm\\shell\\open\\command",
            "",
            &command(&shell_exe, ""),
        );
        // Applications\<exe> SupportedTypes + FriendlyAppName.
        classes
            .subkeys
            .insert("Applications".into(), vec!["GoodPlayer.exe".into()]);
        classes.value_names.insert(
            "Applications\\GoodPlayer.exe\\SupportedTypes".into(),
            vec![".m3u8".into()],
        );
        put(
            &mut classes,
            "Applications\\GoodPlayer.exe",
            "FriendlyAppName",
            "Good Player",
        );
        put(
            &mut classes,
            "Applications\\GoodPlayer.exe\\shell\\open\\command",
            "",
            &command(&player_exe, ""),
        );
        let handlers = windows_video_players_from(&classes, &user, &machine);
        assert_eq!(handlers.len(), 2);
        assert_eq!(handlers[0].executable, player_exe);
        assert_eq!(handlers[0].name, "GoodPlayer");
        assert_eq!(handlers[0].arguments, vec!["--flag"]);
        assert_eq!(handlers[1].executable, second_exe);
    }

    /// TST-08: `Native.toString` stops at the first NUL; a REG_SZ stored with extra NULs still
    /// names its ProgId and command.
    #[test]
    fn registry_strings_stop_at_the_first_nul() {
        let units = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        assert_eq!(registry_string(&units("VLC.mp4\0\0")).as_deref(), Some("VLC.mp4"));
        assert_eq!(registry_string(&units("VLC.mp4")).as_deref(), Some("VLC.mp4"));
        assert_eq!(registry_string(&units("\0junk")), None);
        assert_eq!(registry_string(&[]), None);
    }

    /// TST-08: the Windows installs upstream detects (`VideoHandler.kt:26-67`,
    /// `WindowsVideoPlayers.kt:34-67`), built as fake registry and folder layouts: per-user (HKCU
    /// and `%LOCALAPPDATA%\Programs`), Program Files, scoop, a portable copy or winget link on
    /// PATH, PotPlayer and MPC-BE through their registrations, mpv.net through OpenWithProgids,
    /// Windows Media Player's `%L` command. A Store app (an `AppX…` ProgId with no open command)
    /// is not detected, as upstream.
    #[test]
    fn windows_detection_covers_per_user_portable_and_registered_players() {
        let dir = temp_dir("wininstalls");
        let program_files = dir.join("Program Files");
        let program_files_x86 = dir.join("Program Files (x86)");
        let local = dir.join("AppData/Local");
        let home = dir.join("User");
        let pot = program_files.join("DAUM/PotPlayer/PotPlayerMini64.exe");
        let mpc_be = program_files.join("MPC-BE x64/mpc-be64.exe");
        let mpvnet = local.join("Programs/mpv.net/mpvnet.exe");
        let wmp = program_files_x86.join("Windows Media Player/wmplayer.exe");
        for exe in [&pot, &mpc_be, &mpvnet, &wmp] {
            make_executable(exe);
        }
        let quoted = |exe: &Path, extra: &str| format!("\"{}\" {extra}\"%1\"", exe.display());
        let put = |registry: &mut FakeRegistry, path: &str, name: &str, value: &str| {
            registry
                .values
                .insert((path.to_string(), name.to_string()), value.to_string());
        };
        let (mut classes, mut user, mut machine) = (
            FakeRegistry::default(),
            FakeRegistry::default(),
            FakeRegistry::default(),
        );
        // PotPlayer: HKLM RegisteredApplications → Capabilities\FileAssociations → ProgId.
        machine.value_names.insert(
            "Software\\RegisteredApplications".into(),
            vec!["PotPlayer64".into()],
        );
        put(
            &mut machine,
            "Software\\RegisteredApplications",
            "PotPlayer64",
            "SOFTWARE\\DAUM\\PotPlayer64\\Capabilities",
        );
        put(
            &mut machine,
            "SOFTWARE\\DAUM\\PotPlayer64\\Capabilities\\FileAssociations",
            ".mkv",
            "PotPlayerMini64.MKV",
        );
        put(
            &mut classes,
            "PotPlayerMini64.MKV\\shell\\open\\command",
            "",
            &quoted(&pot, ""),
        );
        // MPC-BE: only `Applications\<exe>\SupportedTypes`, no FriendlyAppName.
        classes.subkeys.insert(
            "Applications".into(),
            vec!["mpc-be64.exe".into(), "Store.exe".into()],
        );
        classes.value_names.insert(
            "Applications\\mpc-be64.exe\\SupportedTypes".into(),
            vec![".MP4".into()],
        );
        put(
            &mut classes,
            "Applications\\mpc-be64.exe\\shell\\open\\command",
            "",
            &quoted(&mpc_be, ""),
        );
        // A Store app: an AppX ProgId and an Applications entry without an open command.
        classes.value_names.insert(
            "Applications\\Store.exe\\SupportedTypes".into(),
            vec![".mp4".into()],
        );
        // mpv.net (per-user install): HKCU UserChoice and OpenWithProgids.
        put(
            &mut user,
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.mp4\\UserChoice",
            "ProgId",
            "AppXk0g4vb8gvt7b93tg50ybcy892pge6jmt",
        );
        classes.value_names.insert(
            ".mkv\\OpenWithProgids".into(),
            vec![
                "AppX6eg8h5sxqq90pv53845wmnbewywdqq5h".into(),
                "mpv.net.mkv".into(),
            ],
        );
        put(
            &mut classes,
            "mpv.net.mkv\\shell\\open\\command",
            "",
            &quoted(&mpvnet, ""),
        );
        // Windows Media Player: `/Open "%L"` after an expanded `%ProgramFiles(x86)%`.
        put(&mut classes, ".avi", "", "WMP11.AssocFile.AVI");
        put(
            &mut classes,
            "WMP11.AssocFile.AVI\\shell\\open\\command",
            "",
            &format!("\"{}\" /prefetch:8 /Open \"%L\"", wmp.display()),
        );
        let handlers = windows_video_players_from(&classes, &user, &machine);
        let found: Vec<(&str, PathBuf, Vec<String>)> = handlers
            .iter()
            .map(|handler| {
                (
                    handler.name.as_str(),
                    handler.executable.clone(),
                    handler.arguments.clone(),
                )
            })
            .collect();
        assert_eq!(
            found,
            vec![
                ("PotPlayer64", pot.clone(), vec![]),
                ("mpvnet", mpvnet.clone(), vec![]),
                (
                    "wmplayer",
                    wmp.clone(),
                    vec!["/prefetch:8".to_string(), "/Open".to_string()]
                ),
                ("mpc-be64", mpc_be.clone(), vec![]),
            ]
        );

        // Known locations: VLC per user, mpv through scoop; neither registered.
        let vlc = local.join("Programs/VideoLAN/VLC/vlc.exe");
        let scoop_mpv = home.join("scoop/apps/mpv/current/mpv.exe");
        for exe in [&vlc, &scoop_mpv] {
            make_executable(exe);
        }
        let env = HashMap::from([
            ("ProgramFiles".to_string(), program_files.display().to_string()),
            (
                "ProgramFiles(x86)".to_string(),
                program_files_x86.display().to_string(),
            ),
            ("LOCALAPPDATA".to_string(), local.display().to_string()),
        ]);
        let players = detect_installed_players_in(DesktopOs::Windows, &env, &home, &handlers);
        let listed: Vec<(&str, &str, &Path)> = players
            .iter()
            .map(|player| {
                (
                    player.app.id.as_str(),
                    player.app.name.as_str(),
                    player.executable.as_path(),
                )
            })
            .collect();
        assert_eq!(
            &listed[..2],
            &[("mpv", "mpv", scoop_mpv.as_path()), ("vlc", "VLC", vlc.as_path())]
        );
        // Registered players follow, sorted by name, with no playback options.
        assert_eq!(
            players[2..]
                .iter()
                .map(|player| player.app.name.as_str())
                .collect::<Vec<_>>(),
            vec!["mpc-be64", "mpvnet", "PotPlayer64", "wmplayer"]
        );
        assert!(
            players[2..]
                .iter()
                .all(|player| player.app.id.starts_with("app-") && !player.app.supports_playback_options)
        );

        // A portable mpv or a winget link found only on PATH.
        let links = local.join("Microsoft/WinGet/Links");
        make_executable(&links.join("mpv.exe"));
        let path_only = HashMap::from([("PATH".to_string(), links.display().to_string())]);
        let players = detect_installed_players_in(DesktopOs::Windows, &path_only, &dir.join("nobody"), &[]);
        assert_eq!(players.len(), 1);
        assert_eq!(players[0].executable, links.join("mpv.exe"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// TST-08 live check of the real registry and folders (read only): `cargo test -p
    /// nuvio-desktop live_windows_detection -- --ignored --nocapture` lists what this PC offers.
    #[test]
    #[ignore = "reads the real Windows registry and Program Files"]
    fn live_windows_detection_lists_the_installed_players() {
        let env: HashMap<String, String> = [
            "PATH",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramW6432",
            "LOCALAPPDATA",
        ]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok().map(|value| (key.to_owned(), value)))
        .collect();
        let home = PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default());
        let players =
            detect_installed_players_in(host_os(), &env, &home, &platform_registered_video_players());
        for player in &players {
            eprintln!(
                "{} | {} | {} | {:?}",
                player.app.id,
                player.app.name,
                player.executable.display(),
                player.arguments
            );
        }
    }

    /// The regular installers' registry entries for VLC, SMPlayer and Windows Media Player,
    /// with the files under Program Files.
    fn tester_layout(
        dir: &Path,
    ) -> (
        FakeRegistry,
        FakeRegistry,
        FakeRegistry,
        HashMap<String, String>,
        [PathBuf; 3],
    ) {
        let program_files = dir.join("Program Files");
        let program_files_x86 = dir.join("Program Files (x86)");
        let vlc = program_files.join("VideoLAN").join("VLC").join("vlc.exe");
        let smplayer = program_files.join("SMPlayer").join("smplayer.exe");
        let wmp = program_files_x86
            .join("Windows Media Player")
            .join("wmplayer.exe");
        for exe in [&vlc, &smplayer, &wmp] {
            make_executable(exe);
        }
        let (classes, user, mut machine) = (
            FakeRegistry::default(),
            FakeRegistry::default(),
            FakeRegistry::default(),
        );
        let mut classes = classes;
        let put = |registry: &mut FakeRegistry, path: &str, name: &str, value: String| {
            registry
                .values
                .insert((path.to_string(), name.to_string()), value);
        };
        machine.value_names.insert(
            "Software\\RegisteredApplications".into(),
            vec!["VLC".into(), "SMPlayer".into(), "Windows Media Player".into()],
        );
        for (app, progid, ext, command) in [
            (
                "VLC",
                "VLC.mp4",
                ".mp4",
                format!("\"{}\" --started-from-file \"%1\"", vlc.display()),
            ),
            (
                "SMPlayer",
                "MPlayerFileVideo",
                ".mkv",
                format!("\"{}\" \"%1\"", smplayer.display()),
            ),
            (
                "Windows Media Player",
                "WMP11.AssocFile.AVI",
                ".avi",
                format!("\"{}\" /prefetch:6 /Open \"%L\"", wmp.display()),
            ),
        ] {
            let capabilities = format!("Software\\Clients\\Media\\{app}\\Capabilities");
            put(
                &mut machine,
                "Software\\RegisteredApplications",
                app,
                capabilities.clone(),
            );
            put(
                &mut machine,
                &format!("{capabilities}\\FileAssociations"),
                ext,
                progid.to_string(),
            );
            put(
                &mut classes,
                &format!("{progid}\\shell\\open\\command"),
                "",
                command,
            );
        }
        let env = HashMap::from([
            ("ProgramFiles".to_string(), program_files.display().to_string()),
            (
                "ProgramFiles(x86)".to_string(),
                program_files_x86.display().to_string(),
            ),
            ("ProgramW6432".to_string(), program_files.display().to_string()),
        ]);
        (classes, user, machine, env, [vlc, smplayer, wmp])
    }

    /// TST-08, the tester's PC: VLC and SMPlayer installed under Program Files and Windows Media
    /// Player, all by their regular installers. Upstream lists VLC (playback options), then
    /// SMPlayer and Windows Media Player as basic players.
    #[test]
    fn windows_tester_layout_lists_vlc_smplayer_and_wmp() {
        let dir = temp_dir("testerpc");
        let (classes, user, machine, env, [vlc, smplayer, wmp]) = tester_layout(&dir);
        let handlers = registered_or_empty(|| windows_video_players_from(&classes, &user, &machine));
        let players = detect_installed_players_in(DesktopOs::Windows, &env, &dir.join("User"), &handlers);
        let listed: Vec<(&str, &str, bool, &Path)> = players
            .iter()
            .map(|player| {
                (
                    player.app.id.as_str(),
                    player.app.name.as_str(),
                    player.app.supports_playback_options,
                    player.executable.as_path(),
                )
            })
            .collect();
        assert_eq!(listed[0], ("vlc", "VLC", true, vlc.as_path()));
        assert_eq!(
            listed[1..]
                .iter()
                .map(|(_, name, options, path)| (*name, *options, *path))
                .collect::<Vec<_>>(),
            vec![
                ("SMPlayer", false, smplayer.as_path()),
                ("Windows Media Player", false, wmp.as_path())
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// TST-08: a registry scan that fails still leaves VLC from Program Files (`runCatching`).
    #[test]
    fn a_failing_registry_scan_keeps_the_known_players() {
        struct Failing;
        impl RegistryReader for Failing {
            fn read(&self, _: &str, _: &str) -> Option<String> {
                panic!("registry read failed")
            }
            fn names(&self, _: &str, _: bool) -> Vec<String> {
                vec!["Broken".into()]
            }
        }
        let dir = temp_dir("failingreg");
        let (_, _, _, env, [vlc, ..]) = tester_layout(&dir);
        let handlers = registered_or_empty(|| windows_video_players_from(&Failing, &Failing, &Failing));
        assert!(handlers.is_empty());
        let players = detect_installed_players_in(DesktopOs::Windows, &env, &dir.join("User"), &handlers);
        assert_eq!(players.len(), 1);
        assert_eq!(
            (players[0].app.id.as_str(), players[0].executable.as_path()),
            ("vlc", vlc.as_path())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `customPlayer` and `toPlayer(custom = true)`: the label of a chosen mpv/VLC names the folder
    /// that holds the file (`executable.parentFile.name`); any other file keeps its own name.
    #[test]
    fn custom_players_name_the_folder_that_holds_them() {
        let dir = temp_dir("custom");
        let vlc = dir.join("VideoLAN/VLC/vlc.exe");
        let other = dir.join("Tools/Player Two.exe");
        for exe in [&vlc, &other] {
            make_executable(exe);
        }
        let player = player_from_handler(&custom_handler(&vlc), DesktopOs::Windows, true).unwrap();
        assert_eq!(player.app.name, "VLC (VLC)");
        assert!(player.app.id.starts_with("custom-"));
        assert_eq!(player.protocol.as_deref(), Some("vlc"));
        let player = player_from_handler(&custom_handler(&other), DesktopOs::Windows, true).unwrap();
        assert_eq!(player.app.name, "Player Two");
        assert!(same_executable(
            DesktopOs::Windows,
            &vlc,
            Path::new(&vlc.display().to_string().to_uppercase())
        ));
        assert!(!same_executable(
            DesktopOs::Linux,
            Path::new("/a/VLC"),
            Path::new("/a/vlc")
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `VideoHandler.kt:73-81`: a wrapped iOS app uses `WrappedBundle`, a bundle with no
    /// executable file is not a player.
    #[test]
    fn mac_bundles_use_wrapped_bundles_and_need_an_executable() {
        let dir = temp_dir("macbundle");
        let wrapped = dir.join("Wrapped.app");
        std::fs::create_dir_all(wrapped.join("WrappedBundle")).unwrap();
        std::fs::write(wrapped.join("WrappedBundle/Info.plist"), "<plist/>").unwrap();
        make_executable(&wrapped.join("WrappedBundle/Wrapped"));
        let handler = VideoHandler {
            executable: wrapped.clone(),
            name: "Wrapped".into(),
            arguments: Vec::new(),
        };
        let player = player_from_handler(&handler, DesktopOs::MacOs, false).unwrap();
        assert_eq!(player.executable, wrapped);
        let empty = dir.join("Empty.app");
        std::fs::create_dir_all(empty.join("Contents/MacOS")).unwrap();
        std::fs::write(empty.join("Contents/Info.plist"), "<plist/>").unwrap();
        let handler = VideoHandler {
            executable: empty,
            name: "Empty".into(),
            arguments: Vec::new(),
        };
        assert!(player_from_handler(&handler, DesktopOs::MacOs, false).is_none());
        let vlc = dir.join("VLC.app");
        std::fs::create_dir_all(vlc.join("Contents/MacOS")).unwrap();
        std::fs::write(vlc.join("Contents/Info.plist"), "<plist/>").unwrap();
        make_executable(&vlc.join("Contents/MacOS/VLC"));
        let handler = VideoHandler {
            executable: vlc.clone(),
            name: "VLC".into(),
            arguments: Vec::new(),
        };
        let player = player_from_handler(&handler, DesktopOs::MacOs, false).unwrap();
        assert_eq!(player.executable, vlc.join("Contents/MacOS/VLC"));
        assert_eq!(player.app.id, "vlc");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_video_handler_validates_command_lines() {
        let dir = temp_dir("winhandler");
        let exe = dir.join("Video.exe");
        make_executable(&exe);
        let handler = windows_video_handler(
            &format!("\"{}\" --fullscreen \"%1\"", exe.display()),
            Some("My Video"),
        )
        .unwrap();
        assert_eq!(handler.name, "My Video");
        assert_eq!(handler.arguments, vec!["--fullscreen"]);
        assert!(windows_video_handler(&format!("{} %1", exe.display()), None).is_some());
        assert!(windows_video_handler("cmd.exe \"%1\"", None).is_none());
        assert!(windows_video_handler("\\\\server\\share\\player.exe \"%1\"", None).is_none());
        let browser = dir.join("msedge.exe");
        make_executable(&browser);
        assert!(windows_video_handler(&format!("\"{}\" \"%1\"", browser.display()), None).is_none());
        assert!(windows_video_handler("not a command", None).is_none());
    }

    #[test]
    fn linux_video_handler_filters_and_launches_flatpak_through_gio() {
        let dir = temp_dir("linuxhandler");
        let bin = dir.join("bin");
        let desktop = dir.join("flatpak-player.desktop");
        std::fs::create_dir_all(&bin).unwrap();
        make_executable(&bin.join("myplayer"));
        make_executable(&bin.join("flatpak"));
        make_executable(&bin.join("gio"));
        make_executable(&bin.join("env"));
        std::fs::write(&desktop, "[Desktop Entry]\nName=Flatpak Player\n").unwrap();
        let path_env = bin.display().to_string();
        let handler = linux_video_handler(
            "My Player",
            "myplayer",
            Some("AudioVideo;Player;"),
            &["video/mp4".into()],
            None,
            &path_env,
        )
        .unwrap();
        assert_eq!(handler.name, "My Player");
        assert_eq!(handler.executable, bin.join("myplayer"));
        assert!(
            linux_video_handler(
                "Editor",
                "myplayer",
                Some("AudioVideo;Editor;"),
                &["video/mp4".into()],
                None,
                &path_env,
            )
            .is_none()
        );
        assert!(
            linux_video_handler(
                "Music",
                "myplayer",
                Some("Player;"),
                &["audio/mpeg".into()],
                None,
                &path_env,
            )
            .is_none()
        );
        assert!(
            linux_video_handler(
                "Missing",
                "does-not-exist",
                Some("Player;"),
                &["video/mp4".into()],
                None,
                &path_env,
            )
            .is_none()
        );
        let flatpak = linux_video_handler(
            "Flatpak Player",
            "flatpak",
            Some("Player;"),
            &["video/mkv".into()],
            Some(&desktop.display().to_string()),
            &path_env,
        )
        .unwrap();
        assert_eq!(flatpak.name, "Flatpak Player (Flatpak)");
        assert_eq!(flatpak.executable, bin.join("gio"));
        assert_eq!(flatpak.arguments[0], "launch");
        assert_eq!(flatpak.arguments[1], desktop.display().to_string());
        assert!(
            linux_video_handler(
                "Flatpak Player",
                "flatpak",
                Some("Player;"),
                &["video/mkv".into()],
                None,
                &path_env,
            )
            .is_none()
        );
        let env_handler = linux_video_handler(
            "Env Player",
            "env",
            Some("Player;"),
            &["video/mkv".into()],
            Some(&desktop.display().to_string()),
            &path_env,
        )
        .unwrap();
        assert_eq!(env_handler.name, "Env Player");
    }

    #[test]
    fn mac_app_list_applies_category_executable_and_viewer_filters() {
        let dir = temp_dir("macapps");
        let apps = dir.join("Applications");
        let write_bundle = |name: &str, plist: &str, executable: bool| {
            let bundle = apps.join(format!("{name}.app"));
            let contents = bundle.join("Contents");
            std::fs::create_dir_all(contents.join("MacOS")).unwrap();
            std::fs::write(contents.join("Info.plist"), plist).unwrap();
            if executable {
                make_executable(&contents.join("MacOS").join(name));
            }
            bundle
        };
        let viewer = write_bundle(
            "VideoPlayer",
            r#"<plist><dict>
<key>CFBundleExecutable</key><string>VideoPlayer</string>
<key>LSApplicationCategoryType</key><string>public.app-category.video</string>
<key>CFBundleDocumentTypes</key><array><dict>
<key>CFBundleTypeRole</key><string>Viewer</string>
</dict></array>
</dict></plist>"#,
            true,
        );
        write_bundle(
            "Productivity",
            r#"<plist><dict>
<key>CFBundleExecutable</key><string>Productivity</string>
<key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
<key>CFBundleDocumentTypes</key><array><dict>
<key>CFBundleTypeRole</key><string>Viewer</string>
</dict></array>
</dict></plist>"#,
            true,
        );
        write_bundle(
            "Editor",
            r#"<plist><dict>
<key>CFBundleExecutable</key><string>Editor</string>
<key>CFBundleDocumentTypes</key><array><dict>
<key>CFBundleTypeRole</key><string>Editor</string>
</dict></array>
</dict></plist>"#,
            true,
        );
        write_bundle(
            "NoExec",
            r#"<plist><dict>
<key>CFBundleExecutable</key><string>NoExec</string>
<key>CFBundleDocumentTypes</key><array><dict>
<key>CFBundleTypeRole</key><string>Viewer</string>
</dict></array>
</dict></plist>"#,
            false,
        );
        let found = macos_video_applications_in(&[apps]);
        assert_eq!(found, vec![viewer]);
    }

    #[test]
    fn mpv_events_handle_match_detach_playlist_end_and_eof() {
        let mut request = request("https://example.invalid/video.mp4");
        request.duration_ms = Some(100_000);
        let mut events = MpvEvents::new(&request);
        let samples = std::cell::RefCell::new(Vec::new());
        let mut on_sample = |sample: ExternalPlaybackSample| samples.borrow_mut().push(sample);
        assert!(!events.accept(
            r#"{"event":"property-change","name":"path","data":"https://example.invalid/video.mp4"}"#,
            0,
            &mut on_sample
        ));
        assert!(!events.accept(
            r#"{"event":"property-change","name":"time-pos","data":12.5}"#,
            1000,
            &mut on_sample
        ));
        assert!(!events.accept(
            r#"{"event":"property-change","name":"pause","data":false}"#,
            1000,
            &mut on_sample
        ));
        events.flush(false, false, 1000, &mut on_sample);
        assert_eq!(samples.borrow().len(), 1);
        assert_eq!(samples.borrow()[0].position_ms, 12_500);
        assert_eq!(samples.borrow()[0].duration_ms, 100_000);
        assert!(samples.borrow()[0].playing);
        assert!(!samples.borrow()[0].ended);
        // A different path detaches and finishes the current monitor.
        let mut detached = MpvEvents::new(&request);
        let mut no_samples = |_: ExternalPlaybackSample| panic!("should not emit before path match");
        assert!(detached.accept(
            r#"{"event":"property-change","name":"path","data":"https://example.invalid/other.mp4"}"#,
            0,
            &mut no_samples
        ));
        let mut ended_samples = Vec::new();
        let mut on_ended = |sample: ExternalPlaybackSample| ended_samples.push(sample);
        let mut eof_events = MpvEvents::new(&request);
        assert!(!eof_events.accept(
            r#"{"event":"property-change","name":"path","data":"https://example.invalid/video.mp4"}"#,
            0,
            &mut on_ended
        ));
        assert!(!eof_events.accept(
            r#"{"event":"property-change","name":"time-pos","data":99}"#,
            1000,
            &mut on_ended
        ));
        assert!(eof_events.accept(
            r#"{"event":"property-change","name":"eof-reached","data":true}"#,
            2000,
            &mut on_ended
        ));
        assert_eq!(ended_samples.len(), 1);
        assert!(ended_samples[0].ended);
        assert_eq!(ended_samples[0].position_ms, 100_000);
        // start-file after matching also finishes the previous file.
        let mut playlist = MpvEvents::new(&request);
        let mut playlist_samples = Vec::new();
        let mut on_playlist = |sample: ExternalPlaybackSample| playlist_samples.push(sample);
        assert!(!playlist.accept(
            r#"{"event":"property-change","name":"path","data":"https://example.invalid/video.mp4"}"#,
            0,
            &mut on_playlist
        ));
        assert!(!playlist.accept(
            r#"{"event":"property-change","name":"time-pos","data":10}"#,
            1000,
            &mut on_playlist
        ));
        assert!(playlist.accept(r#"{"event":"start-file"}"#, 2000, &mut on_playlist));
        assert_eq!(playlist_samples.len(), 1);
        assert!(!playlist_samples[0].ended);
        assert_eq!(playlist_samples[0].position_ms, 10_000);
    }

    #[test]
    fn vlc_events_handle_state_detach_and_playlist_end() {
        let mut request = request("https://example.invalid/video%20one.mp4");
        let mut events = VlcEvents::new(&request);
        assert_eq!(events.source, "https://example.invalid/video one.mp4");
        let samples = std::cell::RefCell::new(Vec::new());
        let mut on_sample = |sample: ExternalPlaybackSample| samples.borrow_mut().push(sample);
        assert!(!events.accept(
            "( new input: https://example.invalid/video one.mp4 )",
            &mut on_sample
        ));
        assert!(events.accept("( state playing )", &mut on_sample));
        assert!(!events.accept("10", &mut on_sample));
        assert!(!events.accept("120", &mut on_sample));
        assert_eq!(samples.borrow().len(), 1);
        assert_eq!(samples.borrow()[0].position_ms, 10_000);
        assert_eq!(samples.borrow()[0].duration_ms, 120_000);
        assert!(samples.borrow()[0].playing);
        // End of playlist within 1 s of the duration marks the final sample ended.
        assert!(!events.accept(
            "( new input: https://example.invalid/video one.mp4 )",
            &mut on_sample
        ));
        assert!(events.accept("( state playing )", &mut on_sample));
        assert!(!events.accept("119", &mut on_sample));
        assert!(!events.accept("120", &mut on_sample));
        events.log("[00000001] main playlist: end of playlist, exiting");
        events.finish(&mut on_sample);
        assert_eq!(samples.borrow().last().unwrap().position_ms, 120_000);
        assert!(samples.borrow().last().unwrap().ended);
        // Opening a different input detaches without emitting more samples.
        let mut detached = VlcEvents::new(&request);
        assert!(!detached.accept("( new input: https://example.invalid/other.mp4 )", &mut on_sample));
        assert!(detached.detached);
        let before = samples.borrow().len();
        assert!(!detached.accept("( state playing )", &mut on_sample));
        assert!(!detached.accept("10", &mut on_sample));
        assert_eq!(samples.borrow().len(), before);
        // Stopped state after a sample also detaches.
        let mut stopped = VlcEvents::new(&request);
        assert!(!stopped.accept(
            "( new input: https://example.invalid/video one.mp4 )",
            &mut on_sample
        ));
        assert!(stopped.accept("( state playing )", &mut on_sample));
        assert!(!stopped.accept("10", &mut on_sample));
        assert!(!stopped.accept("120", &mut on_sample));
        assert!(!stopped.detached);
        assert!(stopped.accept("( state stopped )", &mut on_sample));
        assert!(stopped.detached);
        let _ = request.behavior_hints.take();
    }
    #[test]
    fn filter_local_subtitles_matches_target_languages() {
        let local = vec![
            nuvio_core::streams::StreamSubtitle {
                url: "file:///tmp/pt.srt".into(),
                language: "pt-BR".into(),
                name: Some("Portuguese".into()),
                headers: None,
            },
            nuvio_core::streams::StreamSubtitle {
                url: "file:///tmp/en.srt".into(),
                language: "en".into(),
                name: None,
                headers: None,
            },
        ];
        let targets = nuvio_player::languages::preferred_subtitle_targets("pt-BR", None, &[]);
        let filtered = filter_local_subtitles_by_targets(local, &targets);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].url, "file:///tmp/pt.srt");
        assert_eq!(filtered[0].lang, "pt-BR");
        assert_eq!(filtered[0].name, "Portuguese");
    }
}
