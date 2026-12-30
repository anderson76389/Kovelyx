//! Discord Rich Presence (`DiscordActivity.kt`, `DiscordIpcClient.kt`,
//! `DiscordPresenceManager.kt`, `DiscordRichPresenceStorage.desktop.kt`).
//!
//! The IPC client speaks the local Discord socket framing (little-endian opcode + length, JSON
//! payload) and the manager keeps one `SET_ACTIVITY` connection in step with the app presence.
//! No network access is involved.

use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const DEFAULT_DISCORD_CLIENT_ID: &str = "1538974392376369212";
const OPCODE_HANDSHAKE: i32 = 0;
const OPCODE_FRAME: i32 = 1;
const MAX_FRAME_LENGTH: usize = 1_048_576;
const RECONNECT_DELAY: Duration = Duration::from_secs(15);
const STOP_DELAY: Duration = Duration::from_millis(300);
const WATCHING_ACTIVITY_TYPE: i32 = 3;
const MAX_ACTIVITY_TEXT_LENGTH: usize = 128;
const MAX_ACTIVITY_IMAGE_LENGTH: usize = 300;
const PAUSED_SUFFIX: &str = " • Paused";
const IDLE_DETAILS: &str = "Browsing Nuvio";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppScreenTab {
    Home,
    Search,
    Library,
    Settings,
}

impl AppScreenTab {
    pub fn name(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Search => "Search",
            Self::Library => "Library",
            Self::Settings => "Settings",
        }
    }
}

/// `AppPresenceState` / `PresenceSnapshot` (`AppPresenceState.kt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum PresenceSnapshot {
    Tab {
        tab: AppScreenTab,
    },
    Details {
        title: String,
    },
    Player {
        title: String,
        #[serde(rename = "episodeLabel")]
        episode_label: Option<String>,
        #[serde(rename = "posterUrl")]
        poster_url: Option<String>,
        #[serde(rename = "isPlaying")]
        is_playing: bool,
        #[serde(rename = "positionMs")]
        position_ms: i64,
        #[serde(rename = "durationMs")]
        duration_ms: i64,
    },
}

impl PresenceSnapshot {
    pub fn to_discord_activity(&self, now_ms: i64) -> DiscordActivity {
        match self {
            Self::Tab { tab } => DiscordActivity {
                activity_type: WATCHING_ACTIVITY_TYPE,
                details: Some(format!("Browsing {}", tab.name())),
                ..Default::default()
            },
            Self::Details { title } => DiscordActivity {
                activity_type: WATCHING_ACTIVITY_TYPE,
                details: to_discord_activity_text(
                    Some(&format!("Viewing {title}")),
                    MAX_ACTIVITY_TEXT_LENGTH,
                ),
                ..Default::default()
            },
            Self::Player {
                title,
                episode_label,
                poster_url,
                is_playing,
                position_ms,
                duration_ms,
            } => {
                let episode = episode_label.as_deref().map(to_discord_episode_label);
                let display_title = to_discord_activity_text(Some(title.as_str()), MAX_ACTIVITY_TEXT_LENGTH);
                let start_secs = (now_ms - position_ms) / 1_000;
                let state = if *is_playing {
                    episode
                        .as_deref()
                        .and_then(|episode| to_discord_activity_text(Some(episode), MAX_ACTIVITY_TEXT_LENGTH))
                } else {
                    episode
                        .as_deref()
                        .and_then(|episode| {
                            to_discord_activity_text(
                                Some(episode),
                                MAX_ACTIVITY_TEXT_LENGTH - PAUSED_SUFFIX.encode_utf16().count(),
                            )
                        })
                        .map(|text| format!("{}{PAUSED_SUFFIX}", text.trim_end()))
                        .or_else(|| Some("Paused".to_string()))
                };
                let timestamps = if *is_playing {
                    Some(DiscordActivityTimestamps {
                        start: Some(start_secs),
                        end: if *duration_ms > 0 {
                            Some(start_secs + duration_ms / 1_000)
                        } else {
                            None
                        },
                    })
                } else {
                    None
                };
                let assets = poster_url
                    .as_deref()
                    .and_then(|url| to_discord_activity_image(Some(url)))
                    .map(|url| DiscordActivityAssets {
                        large_image: Some(url),
                        large_text: display_title.clone(),
                    });
                DiscordActivity {
                    activity_type: WATCHING_ACTIVITY_TYPE,
                    name: display_title.clone(),
                    details: display_title,
                    state,
                    timestamps,
                    assets,
                }
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordActivity {
    #[serde(rename = "type")]
    pub activity_type: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamps: Option<DiscordActivityTimestamps>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assets: Option<DiscordActivityAssets>,
}

impl DiscordActivity {
    fn without_optional_fields(&self) -> Self {
        Self {
            name: None,
            assets: None,
            ..self.clone()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordActivityTimestamps {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordActivityAssets {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub large_image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub large_text: Option<String>,
}

/// Shown when nothing has been published yet, so the profile still reads "Watching Nuvio".
pub fn idle_activity() -> DiscordActivity {
    DiscordActivity {
        activity_type: WATCHING_ACTIVITY_TYPE,
        details: Some(IDLE_DETAILS.to_string()),
        ..Default::default()
    }
}

/// `String.toDiscordEpisodeLabel`: `S1E2 - Title` → `S1, E2: Title`.
pub fn to_discord_episode_label(input: &str) -> String {
    let trimmed = input.trim();
    let Some(rest) = trimmed.strip_prefix('S') else {
        return input.to_string();
    };
    let season_end = rest.find(|ch: char| !ch.is_ascii_digit()).unwrap_or(rest.len());
    if season_end == 0 {
        return input.to_string();
    }
    let season = &rest[..season_end];
    let Some(rest) = rest[season_end..].strip_prefix('E') else {
        return input.to_string();
    };
    let episode_end = rest.find(|ch: char| !ch.is_ascii_digit()).unwrap_or(rest.len());
    if episode_end == 0 {
        return input.to_string();
    }
    let episode = &rest[..episode_end];
    let trailing = &rest[episode_end..];
    let title = if trailing.is_empty() {
        ""
    } else {
        let after_spaces = trailing.trim_start();
        let Some(after_dash) = after_spaces.strip_prefix('-') else {
            return input.to_string();
        };
        after_dash.trim()
    };
    if title.is_empty() {
        format!("S{season}, E{episode}")
    } else {
        format!("S{season}, E{episode}: {title}")
    }
}

/// `String?.toDiscordActivityText`: 2..128 characters, cut on a UTF-16 code-point boundary.
pub fn to_discord_activity_text(input: Option<&str>, max_length: usize) -> Option<String> {
    let text = input?.trim();
    if text.is_empty() {
        return None;
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let truncated = units.len() > max_length;
    let mut clamped = if truncated {
        let mut cut = units[..max_length.saturating_sub(1)].to_vec();
        if cut.last().is_some_and(|unit| (0xD800..=0xDBFF).contains(unit)) {
            cut.pop();
        }
        let decoded = String::from_utf16_lossy(&cut);
        format!("{}…", decoded.trim_end())
    } else {
        String::from_utf16_lossy(&units)
    };
    while clamped.encode_utf16().count() < 2 {
        clamped.push(' ');
    }
    Some(clamped)
}

/// `String?.toDiscordActivityImage`: an http(s) URL of at most 300 characters.
pub fn to_discord_activity_image(input: Option<&str>) -> Option<String> {
    let url = input?.trim();
    if url.is_empty() || url.encode_utf16().count() > MAX_ACTIVITY_IMAGE_LENGTH {
        return None;
    }
    let lower = url.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://")).then(|| url.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetActivityResult {
    Applied,
    Rejected,
    Disconnected,
}

trait DiscordPipe {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()>;
    fn read_exact(&mut self, buffer: &mut [u8]) -> io::Result<()>;
    fn close(&mut self);
}

#[cfg(windows)]
struct WindowsNamedPipe(std::fs::File);

#[cfg(windows)]
impl DiscordPipe for WindowsNamedPipe {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        use std::io::Write;
        self.0.write_all(bytes)
    }

    fn read_exact(&mut self, buffer: &mut [u8]) -> io::Result<()> {
        use std::io::Read;
        self.0.read_exact(buffer)
    }

    fn close(&mut self) {
        // Dropping the handle closes the named pipe; no extra call is needed.
    }
}

#[cfg(unix)]
struct UnixSocketPipe(std::os::unix::net::UnixStream);

#[cfg(unix)]
impl DiscordPipe for UnixSocketPipe {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        use std::io::Write;
        self.0.write_all(bytes)
    }

    fn read_exact(&mut self, buffer: &mut [u8]) -> io::Result<()> {
        use std::io::Read;
        self.0.read_exact(buffer)
    }

    fn close(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}

#[cfg(windows)]
fn open_transport() -> Option<Box<dyn DiscordPipe>> {
    for index in 0..=9 {
        if let Ok(file) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(format!(r"\\.\pipe\discord-ipc-{index}"))
        {
            return Some(Box::new(WindowsNamedPipe(file)));
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn prepare_linux_pipe(stream: &std::os::unix::net::UnixStream) -> Option<()> {
    // /tmp is shared. Check the connected peer before sending the handshake.
    if rustix::net::sockopt::socket_peercred(stream).ok()?.uid != rustix::process::geteuid() {
        return None;
    }
    let timeout = Some(Duration::from_secs(2));
    stream.set_read_timeout(timeout).ok()?;
    stream.set_write_timeout(timeout).ok()?;
    Some(())
}

#[cfg(unix)]
fn open_transport() -> Option<Box<dyn DiscordPipe>> {
    let mut directories = Vec::new();
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|dir| dir.is_absolute())
    {
        directories.push(dir.clone());
        #[cfg(target_os = "linux")]
        directories.push(dir.join("app/com.discordapp.Discord"));
    }
    if let Some(dir) = std::env::var_os("TMPDIR")
        .map(std::path::PathBuf::from)
        .filter(|dir| dir.is_absolute())
    {
        directories.push(dir);
    }
    directories.push(std::path::PathBuf::from("/tmp"));
    directories.push(std::path::PathBuf::from("/var/run"));
    for directory in directories {
        for index in 0..=9 {
            let path = directory.join(format!("discord-ipc-{index}"));
            if !path.exists() {
                continue;
            }
            if let Ok(stream) = std::os::unix::net::UnixStream::connect(&path) {
                #[cfg(target_os = "linux")]
                if prepare_linux_pipe(&stream).is_none() {
                    continue;
                }
                #[cfg(not(target_os = "linux"))]
                if stream.set_read_timeout(Some(Duration::from_secs(2))).is_err()
                    || stream.set_write_timeout(Some(Duration::from_secs(2))).is_err()
                {
                    continue;
                }
                return Some(Box::new(UnixSocketPipe(stream)));
            }
        }
    }
    None
}

#[cfg(not(any(windows, unix)))]
fn open_transport() -> Option<Box<dyn DiscordPipe>> {
    None
}

fn write_frame(pipe: &mut dyn DiscordPipe, opcode: i32, payload: &str) -> io::Result<()> {
    let payload_bytes = payload.as_bytes();
    let length = i32::try_from(payload_bytes.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "discord payload too large"))?;
    let mut header = [0_u8; 8];
    header[..4].copy_from_slice(&opcode.to_le_bytes());
    header[4..].copy_from_slice(&length.to_le_bytes());
    pipe.write_all(&header)?;
    pipe.write_all(payload_bytes)
}

fn read_frame(pipe: &mut dyn DiscordPipe) -> io::Result<(i32, String)> {
    let mut header = [0_u8; 8];
    pipe.read_exact(&mut header)?;
    let opcode = i32::from_le_bytes(header[..4].try_into().unwrap());
    let length = i32::from_le_bytes(header[4..].try_into().unwrap());
    if !(0..=MAX_FRAME_LENGTH as i32).contains(&length) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unreasonable discord ipc frame length: {length}"),
        ));
    }
    let mut payload = vec![0_u8; length as usize];
    if length > 0 {
        pipe.read_exact(&mut payload)?;
    }
    let text = String::from_utf8(payload)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid discord frame utf8"))?;
    Ok((opcode, text))
}

static NONCE_COUNTER: AtomicU64 = AtomicU64::new(1);

fn next_nonce() -> String {
    let counter = NONCE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    let pid = std::process::id() as u64;
    let mut state = now ^ (pid << 32) ^ counter.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let high = next();
    let low = next();
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        (high >> 32) as u32,
        (high >> 16) as u16,
        high as u16 & 0x0FFF,
        ((low >> 48) as u16 & 0x3FFF) | 0x8000,
        low & 0xFFFF_FFFF_FFFF
    )
}

struct DiscordIpcClient {
    client_id: String,
    pid: u32,
    pipe: Option<Box<dyn DiscordPipe>>,
    transport_factory: Box<dyn Fn() -> Option<Box<dyn DiscordPipe>>>,
}

impl DiscordIpcClient {
    fn new(client_id: impl Into<String>) -> Self {
        Self::with_transport(client_id, open_transport)
    }

    fn with_transport(
        client_id: impl Into<String>,
        transport_factory: impl Fn() -> Option<Box<dyn DiscordPipe>> + 'static,
    ) -> Self {
        Self {
            client_id: client_id.into(),
            pid: std::process::id(),
            pipe: None,
            transport_factory: Box::new(transport_factory),
        }
    }

    fn connect(&mut self) -> bool {
        if self.pipe.is_some() {
            return true;
        }
        let Some(mut pipe) = (self.transport_factory)() else {
            return false;
        };
        let handshake = serde_json::json!({
            "v": 1,
            "client_id": self.client_id,
        });
        let connected = write_frame(&mut *pipe, OPCODE_HANDSHAKE, &handshake.to_string())
            .and_then(|_| read_frame(&mut *pipe))
            .ok()
            .is_some_and(|(opcode, payload)| {
                let event = serde_json::from_str::<serde_json::Value>(&payload)
                    .ok()
                    .and_then(|value| value.get("evt").and_then(|evt| evt.as_str()).map(str::to_string));
                opcode == OPCODE_FRAME && event.as_deref() == Some("READY")
            });
        if connected {
            self.pipe = Some(pipe);
            true
        } else {
            pipe.close();
            log::debug!("discord handshake failed");
            false
        }
    }

    fn set_activity(&mut self, activity: Option<&DiscordActivity>) -> SetActivityResult {
        let Some(pipe) = self.pipe.as_deref_mut() else {
            return SetActivityResult::Disconnected;
        };
        let nonce = next_nonce();
        let command = serde_json::json!({
            "cmd": "SET_ACTIVITY",
            "nonce": nonce,
            "args": {
                "pid": self.pid,
                "activity": activity,
            },
        });
        let result = write_frame(pipe, OPCODE_FRAME, &command.to_string())
            .and_then(|_| read_frame(pipe))
            .map_err(|error| {
                log::debug!("discord setActivity failed: {error}");
                error
            });
        let (opcode, payload) = match result {
            Ok(frame) => frame,
            Err(_) => {
                self.disconnect();
                return SetActivityResult::Disconnected;
            }
        };
        let response = serde_json::from_str::<serde_json::Value>(&payload).ok();
        let Some(response) = response else {
            self.disconnect();
            return SetActivityResult::Disconnected;
        };
        let field = |name: &str| response.get(name).and_then(|value| value.as_str());
        let response_command = field("cmd");
        let response_event = field("evt");
        let response_nonce = field("nonce");
        if opcode != OPCODE_FRAME
            || response_command != Some("SET_ACTIVITY")
            || response_nonce != Some(nonce.as_str())
        {
            log::debug!(
                "unexpected Discord response opcode={opcode} cmd={response_command:?} evt={response_event:?}"
            );
            self.disconnect();
            return SetActivityResult::Disconnected;
        }
        if response_event == Some("ERROR") {
            let message = response
                .get("data")
                .and_then(|data| data.get("message"))
                .and_then(|message| message.as_str());
            log::warn!("Discord rejected the activity: {message:?}");
            return SetActivityResult::Rejected;
        }
        SetActivityResult::Applied
    }

    fn publish_activity(&mut self, activity: &DiscordActivity) -> SetActivityResult {
        let result = self.set_activity(Some(activity));
        if result != SetActivityResult::Rejected {
            return result;
        }
        self.set_activity(Some(&activity.without_optional_fields()))
    }

    fn disconnect(&mut self) {
        if let Some(mut pipe) = self.pipe.take() {
            pipe.close();
        }
    }
}

#[derive(Default)]
struct ManagerState {
    enabled: bool,
    shutdown: bool,
    base: Option<PresenceSnapshot>,
    player: Option<PresenceSnapshot>,
    explicit_only: bool,
    explicit: Option<DiscordActivity>,
    version: u64,
}

struct ManagerInner {
    state: Mutex<ManagerState>,
    condvar: Condvar,
}

/// `DiscordPresenceManager`: publishes the active presence while enabled, reconnecting every
/// 15 seconds when Discord is not reachable and clearing the activity when disabled/shutdown.
#[derive(Clone)]
pub struct DiscordPresenceManager {
    inner: Arc<ManagerInner>,
    worker: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl DiscordPresenceManager {
    pub fn new(enabled: bool) -> Self {
        Self::with_client(enabled, false, || {
            DiscordIpcClient::new(DEFAULT_DISCORD_CLIENT_ID)
        })
    }

    /// Native privacy mode: no browsing/idle payload, and no connection until an
    /// allowed activity is supplied. Removing activity sends an actual clear frame.
    pub fn new_explicit() -> Self {
        Self::with_client(true, true, || DiscordIpcClient::new(DEFAULT_DISCORD_CLIENT_ID))
    }

    fn with_client(
        enabled: bool,
        explicit_only: bool,
        factory: impl FnOnce() -> DiscordIpcClient + Send + 'static,
    ) -> Self {
        let inner = Arc::new(ManagerInner {
            state: Mutex::new(ManagerState {
                enabled,
                explicit_only,
                ..Default::default()
            }),
            condvar: Condvar::new(),
        });
        let worker = Arc::new(Mutex::new(None));
        let worker_inner = inner.clone();
        let handle = std::thread::Builder::new()
            .name("nuvio-discord-presence".into())
            .spawn(move || worker_loop(worker_inner, factory()))
            .ok();
        if let Ok(mut guard) = worker.lock() {
            *guard = handle;
        }
        Self { inner, worker }
    }

    pub fn enabled(&self) -> bool {
        self.inner
            .state
            .lock()
            .map(|state| state.enabled)
            .unwrap_or(false)
    }

    pub fn set_enabled(&self, enabled: bool) {
        if let Ok(mut state) = self.inner.state.lock()
            && state.enabled != enabled
        {
            state.enabled = enabled;
            state.version = state.version.wrapping_add(1);
            self.inner.condvar.notify_all();
        }
    }

    pub fn publish_base(&self, snapshot: Option<PresenceSnapshot>) {
        if let Ok(mut state) = self.inner.state.lock()
            && state.base != snapshot
        {
            state.base = snapshot;
            state.version = state.version.wrapping_add(1);
            self.inner.condvar.notify_all();
        }
    }

    pub fn set_player(&self, snapshot: Option<PresenceSnapshot>) {
        if let Ok(mut state) = self.inner.state.lock()
            && state.player != snapshot
        {
            state.player = snapshot;
            state.version = state.version.wrapping_add(1);
            self.inner.condvar.notify_all();
        }
    }

    pub fn publish_explicit(&self, activity: Option<DiscordActivity>) {
        if let Ok(mut state) = self.inner.state.lock()
            && state.explicit_only
            && state.explicit != activity
        {
            state.explicit = activity;
            state.version = state.version.wrapping_add(1);
            self.inner.condvar.notify_all();
        }
    }

    pub fn shutdown(&self) {
        if let Ok(mut state) = self.inner.state.lock() {
            state.shutdown = true;
            state.version = state.version.wrapping_add(1);
            self.inner.condvar.notify_all();
        }
        if let Ok(mut guard) = self.worker.lock()
            && let Some(handle) = guard.take()
        {
            // Bound the wait so a Discord pipe that stops answering cannot block app exit.
            let deadline = Instant::now() + Duration::from_secs(1);
            while !handle.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn wait_while_enabled(inner: &ManagerInner, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    let Ok(mut state) = inner.state.lock() else {
        return;
    };
    while state.enabled && !state.shutdown && (!state.explicit_only || state.explicit.is_some()) {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let Ok((guard, _)) = inner.condvar.wait_timeout(state, deadline - now) else {
            return;
        };
        state = guard;
    }
}

fn worker_loop(inner: Arc<ManagerInner>, mut client: DiscordIpcClient) {
    loop {
        {
            let Ok(mut state) = inner.state.lock() else {
                return;
            };
            while (!state.enabled || (state.explicit_only && state.explicit.is_none())) && !state.shutdown {
                let Ok(guard) = inner.condvar.wait(state) else {
                    return;
                };
                state = guard;
            }
            if state.shutdown {
                return;
            }
        }
        if !client.connect() {
            wait_while_enabled(&inner, RECONNECT_DELAY);
            if inner.state.lock().map(|state| state.shutdown).unwrap_or(true) {
                return;
            }
            continue;
        }
        let mut last_activity: Option<DiscordActivity> = None;
        let mut disconnected = false;
        loop {
            let (version, activity) = {
                let Ok(state) = inner.state.lock() else {
                    return;
                };
                if state.shutdown {
                    drop(state);
                    if last_activity.is_some() {
                        let _ = client.set_activity(None);
                    }
                    std::thread::sleep(STOP_DELAY);
                    client.disconnect();
                    return;
                }
                if !state.enabled {
                    drop(state);
                    if last_activity.is_some() {
                        let _ = client.set_activity(None);
                    }
                    std::thread::sleep(STOP_DELAY);
                    client.disconnect();
                    break;
                }
                let activity = if state.explicit_only {
                    state.explicit.clone()
                } else {
                    Some(
                        state
                            .player
                            .as_ref()
                            .or(state.base.as_ref())
                            .map(|snapshot| snapshot.to_discord_activity(now_ms()))
                            .unwrap_or_else(idle_activity),
                    )
                };
                (state.version, activity)
            };
            if last_activity != activity {
                let result = match &activity {
                    Some(activity) => client.publish_activity(activity),
                    None => client.set_activity(None),
                };
                if result == SetActivityResult::Disconnected
                    || (activity.is_none() && result == SetActivityResult::Rejected)
                {
                    client.disconnect();
                    disconnected = true;
                    break;
                }
                // Remember even a rejected activity so the same payload is not re-sent.
                last_activity = activity;
            }
            let Ok(mut state) = inner.state.lock() else {
                return;
            };
            while state.version == version && state.enabled && !state.shutdown {
                let Ok(guard) = inner.condvar.wait(state) else {
                    return;
                };
                state = guard;
            }
            drop(state);
        }
        if disconnected {
            wait_while_enabled(&inner, RECONNECT_DELAY);
            let shutdown = inner.state.lock().map(|state| state.shutdown).unwrap_or(true);
            if shutdown {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_discord_checks_peer_and_keeps_bidirectional_ipc() {
        let (client, server) = std::os::unix::net::UnixStream::pair().unwrap();
        prepare_linux_pipe(&client).expect("same-user socket");
        assert!(client.read_timeout().unwrap().is_some());
        assert!(client.write_timeout().unwrap().is_some());
        let mut client = UnixSocketPipe(client);
        let mut server = UnixSocketPipe(server);
        write_frame(&mut client, OPCODE_HANDSHAKE, "hello").unwrap();
        assert_eq!(
            read_frame(&mut server).unwrap(),
            (OPCODE_HANDSHAKE, "hello".into())
        );
        write_frame(&mut server, OPCODE_FRAME, "welcome").unwrap();
        assert_eq!(read_frame(&mut client).unwrap(), (OPCODE_FRAME, "welcome".into()));
    }

    fn frame(opcode: i32, payload: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&opcode.to_le_bytes());
        bytes.extend_from_slice(&(payload.len() as i32).to_le_bytes());
        bytes.extend_from_slice(payload.as_bytes());
        bytes
    }

    fn decode_frames(bytes: &[u8]) -> Vec<(i32, String)> {
        let mut frames = Vec::new();
        let mut offset = 0;
        while offset + 8 <= bytes.len() {
            let opcode = i32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
            let length = i32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
            let payload = String::from_utf8(bytes[offset + 8..offset + 8 + length].to_vec()).unwrap();
            frames.push((opcode, payload));
            offset += 8 + length;
        }
        frames
    }

    struct BufferPipe {
        reads: VecDeque<u8>,
        writes: Vec<u8>,
    }

    impl DiscordPipe for BufferPipe {
        fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.writes.extend_from_slice(bytes);
            Ok(())
        }

        fn read_exact(&mut self, buffer: &mut [u8]) -> io::Result<()> {
            for byte in buffer {
                *byte = self
                    .reads
                    .pop_front()
                    .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "no scripted response"))?;
            }
            Ok(())
        }

        fn close(&mut self) {}
    }

    #[derive(Default)]
    struct AutoPipeState {
        reads: VecDeque<u8>,
        writes: Vec<u8>,
        parsed: usize,
        reject_first_set_activity: bool,
        set_activity_attempts: u32,
    }

    struct AutoPipe {
        shared: Arc<Mutex<AutoPipeState>>,
    }

    fn advance_frames(state: &mut AutoPipeState) {
        loop {
            let remaining = &state.writes[state.parsed..];
            if remaining.len() < 8 {
                return;
            }
            let opcode = i32::from_le_bytes(remaining[..4].try_into().unwrap());
            let length = i32::from_le_bytes(remaining[4..8].try_into().unwrap());
            if length < 0 || remaining.len() < 8 + length as usize {
                return;
            }
            let payload = String::from_utf8(remaining[8..8 + length as usize].to_vec()).unwrap();
            state.parsed += 8 + length as usize;
            if opcode == 0 {
                let ready = frame(OPCODE_FRAME, r#"{"cmd":"DISPATCH","evt":"READY","data":{}}"#);
                state.reads.extend(ready);
            } else if opcode == 1 {
                let value: serde_json::Value = serde_json::from_str(&payload).unwrap();
                if value.get("cmd").and_then(|cmd| cmd.as_str()) == Some("SET_ACTIVITY") {
                    let nonce = value
                        .get("nonce")
                        .and_then(|nonce| nonce.as_str())
                        .unwrap_or_default()
                        .to_string();
                    state.set_activity_attempts += 1;
                    let reject = state.reject_first_set_activity && state.set_activity_attempts == 1;
                    let response = if reject {
                        serde_json::json!({
                            "cmd": "SET_ACTIVITY",
                            "evt": "ERROR",
                            "nonce": nonce,
                            "data": { "message": "bad" },
                        })
                    } else {
                        serde_json::json!({
                            "cmd": "SET_ACTIVITY",
                            "evt": serde_json::Value::Null,
                            "nonce": nonce,
                            "data": {},
                        })
                    };
                    state.reads.extend(frame(OPCODE_FRAME, &response.to_string()));
                }
            }
        }
    }

    impl DiscordPipe for AutoPipe {
        fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
            let mut state = self.shared.lock().unwrap();
            state.writes.extend_from_slice(bytes);
            advance_frames(&mut state);
            Ok(())
        }

        fn read_exact(&mut self, buffer: &mut [u8]) -> io::Result<()> {
            let mut state = self.shared.lock().unwrap();
            for byte in buffer {
                *byte = state
                    .reads
                    .pop_front()
                    .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "no scripted response"))?;
            }
            Ok(())
        }

        fn close(&mut self) {}
    }

    fn auto_client(state: Arc<Mutex<AutoPipeState>>) -> DiscordIpcClient {
        let factory_state = state;
        DiscordIpcClient::with_transport("client-1", move || {
            Some(Box::new(AutoPipe {
                shared: factory_state.clone(),
            }))
        })
    }

    #[test]
    fn episode_label_matches_upstream() {
        assert_eq!(to_discord_episode_label("S01E02 - Pilot"), "S01, E02: Pilot");
        assert_eq!(to_discord_episode_label("S1E2"), "S1, E2");
        assert_eq!(to_discord_episode_label("S1E2 - "), "S1, E2");
        assert_eq!(to_discord_episode_label("S1E2-Foo"), "S1, E2: Foo");
        assert_eq!(to_discord_episode_label("Movie"), "Movie");
        assert_eq!(to_discord_episode_label(" S1E2 - Pilot "), "S1, E2: Pilot");
    }

    #[test]
    fn activity_text_clamps_on_code_point_boundary_and_pads() {
        assert_eq!(to_discord_activity_text(None, 128), None);
        assert_eq!(to_discord_activity_text(Some("  "), 128), None);
        assert_eq!(to_discord_activity_text(Some("a"), 128).as_deref(), Some("a "));
        let long = "a".repeat(130);
        let clamped = to_discord_activity_text(Some(&long), 128).unwrap();
        assert_eq!(clamped.encode_utf16().count(), 128);
        assert!(clamped.ends_with('\u{2026}'));
        let emoji = "a".repeat(126) + "\u{1F600}";
        let clamped = to_discord_activity_text(Some(&emoji), 128).unwrap();
        assert!(!clamped.contains('\u{FFFD}'));
        assert!(clamped.encode_utf16().count() <= 128);
    }

    #[test]
    fn image_url_validation_matches_upstream() {
        assert_eq!(
            to_discord_activity_image(Some(" https://example.com/a.png ")).as_deref(),
            Some("https://example.com/a.png")
        );
        assert_eq!(
            to_discord_activity_image(Some("HTTP://example.com/a.png")).as_deref(),
            Some("HTTP://example.com/a.png")
        );
        assert_eq!(to_discord_activity_image(Some("ftp://example.com/a.png")), None);
        assert_eq!(to_discord_activity_image(Some("   ")), None);
        assert_eq!(
            to_discord_activity_image(Some(&format!("https://example.com/{}", "a".repeat(290)))),
            None
        );
    }

    #[test]
    fn snapshots_map_to_watching_activities() {
        let tab = PresenceSnapshot::Tab {
            tab: AppScreenTab::Library,
        };
        assert_eq!(
            tab.to_discord_activity(0).details.as_deref(),
            Some("Browsing Library")
        );
        let details: PresenceSnapshot =
            serde_json::from_str(r#"{"kind":"Details","title":"Alpha"}"#).unwrap();
        let activity = details.to_discord_activity(0);
        assert_eq!(activity.activity_type, 3);
        assert_eq!(activity.details.as_deref(), Some("Viewing Alpha"));
        let tab_json: PresenceSnapshot = serde_json::from_str(r#"{"kind":"Tab","tab":"Search"}"#).unwrap();
        assert_eq!(
            tab_json.to_discord_activity(0).details.as_deref(),
            Some("Browsing Search")
        );

        let player = PresenceSnapshot::Player {
            title: "Series".into(),
            episode_label: Some("S1E2 - Episode Two".into()),
            poster_url: Some("https://image.example/poster.jpg".into()),
            is_playing: true,
            position_ms: 5_000,
            duration_ms: 60_000,
        };
        let activity = player.to_discord_activity(10_000);
        assert_eq!(activity.activity_type, 3);
        assert_eq!(activity.name.as_deref(), Some("Series"));
        assert_eq!(activity.details.as_deref(), Some("Series"));
        assert_eq!(activity.state.as_deref(), Some("S1, E2: Episode Two"));
        assert_eq!(
            activity.timestamps,
            Some(DiscordActivityTimestamps {
                start: Some(5),
                end: Some(65),
            })
        );
        assert_eq!(
            activity.assets,
            Some(DiscordActivityAssets {
                large_image: Some("https://image.example/poster.jpg".into()),
                large_text: Some("Series".into()),
            })
        );
        let paused = PresenceSnapshot::Player {
            title: "Series".into(),
            episode_label: Some("S1E2 - Episode Two".into()),
            poster_url: None,
            is_playing: false,
            position_ms: 5_000,
            duration_ms: 0,
        }
        .to_discord_activity(10_000);
        assert_eq!(
            paused.state.as_deref(),
            Some("S1, E2: Episode Two \u{2022} Paused")
        );
        assert!(paused.timestamps.is_none());
        assert!(paused.assets.is_none());
        let idle = idle_activity();
        assert_eq!(idle.activity_type, 3);
        assert_eq!(idle.details.as_deref(), Some("Browsing Nuvio"));
    }

    #[test]
    fn handshake_and_activity_frames_follow_ipc() {
        let state = Arc::new(Mutex::new(AutoPipeState {
            reject_first_set_activity: true,
            ..Default::default()
        }));
        let mut client = auto_client(state.clone());
        assert!(client.connect());
        {
            let frames = decode_frames(&state.lock().unwrap().writes);
            assert_eq!(frames.len(), 1);
            assert_eq!(frames[0].0, OPCODE_HANDSHAKE);
            let handshake: serde_json::Value = serde_json::from_str(&frames[0].1).unwrap();
            assert_eq!(handshake["v"], 1);
            assert_eq!(handshake["client_id"], "client-1");
        }
        let activity = DiscordActivity {
            activity_type: 3,
            name: Some("Series".into()),
            details: Some("Series".into()),
            ..Default::default()
        };
        assert_eq!(client.publish_activity(&activity), SetActivityResult::Applied);
        {
            let frames = decode_frames(&state.lock().unwrap().writes);
            assert_eq!(frames.len(), 3);
            let first: serde_json::Value = serde_json::from_str(&frames[1].1).unwrap();
            assert_eq!(first["cmd"], "SET_ACTIVITY");
            assert_eq!(first["args"]["pid"], std::process::id());
            assert_eq!(first["args"]["activity"]["name"], "Series");
            let retry: serde_json::Value = serde_json::from_str(&frames[2].1).unwrap();
            assert_eq!(retry["cmd"], "SET_ACTIVITY");
            assert_eq!(retry["args"]["activity"]["details"], "Series");
            assert!(retry["args"]["activity"].get("name").is_none());
            assert!(retry["args"]["activity"].get("assets").is_none());
            assert_ne!(first["nonce"], retry["nonce"]);
        }
        assert_eq!(client.set_activity(None), SetActivityResult::Applied);
        {
            let frames = decode_frames(&state.lock().unwrap().writes);
            let clear: serde_json::Value = serde_json::from_str(&frames[3].1).unwrap();
            assert!(clear["args"].get("activity").is_some());
            assert!(clear["args"]["activity"].is_null());
        }
        client.disconnect();
        assert_eq!(
            client.set_activity(Some(&idle_activity())),
            SetActivityResult::Disconnected
        );
    }

    #[test]
    fn frames_are_little_endian_with_validation() {
        let mut writer = BufferPipe {
            reads: VecDeque::new(),
            writes: Vec::new(),
        };
        write_frame(&mut writer, OPCODE_FRAME, "hi").unwrap();
        assert_eq!(writer.writes, vec![1, 0, 0, 0, 2, 0, 0, 0, b'h', b'i']);
        let mut invalid = BufferPipe {
            reads: vec![1, 0, 0, 0, 255, 255, 255, 127].into(),
            writes: Vec::new(),
        };
        assert!(read_frame(&mut invalid).is_err());
    }

    #[test]
    fn explicit_manager_sends_generic_then_null_and_never_opens_idle_transport() {
        let wire = Arc::new(Mutex::new(AutoPipeState::default()));
        let factory_state = wire.clone();
        let manager = DiscordPresenceManager::with_client(true, true, move || auto_client(factory_state));
        manager.publish_base(Some(PresenceSnapshot::Tab {
            tab: AppScreenTab::Home,
        }));
        assert!(wire.lock().unwrap().writes.is_empty());
        let next = DiscordActivity {
            activity_type: WATCHING_ACTIVITY_TYPE,
            details: Some("Watching a movie".into()),
            ..Default::default()
        };
        manager.publish_explicit(Some(next));
        let wait_for = |expected| {
            let until = Instant::now() + Duration::from_secs(2);
            loop {
                if wire.lock().unwrap().set_activity_attempts == expected {
                    break;
                }
                assert!(Instant::now() < until, "missing fake IPC frame {expected}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait_for(1);
        manager.publish_explicit(None);
        wait_for(2);
        manager.shutdown();
        let output = wire.lock().unwrap().writes.clone();
        let mut reader = BufferPipe {
            reads: output.into(),
            writes: Vec::new(),
        };
        assert_eq!(read_frame(&mut reader).unwrap().0, OPCODE_HANDSHAKE);
        let parse = |raw: String| serde_json::from_str::<serde_json::Value>(&raw).unwrap();
        let publish = parse(read_frame(&mut reader).unwrap().1);
        assert_eq!(publish["args"]["activity"]["details"], "Watching a movie");
        let clear = parse(read_frame(&mut reader).unwrap().1);
        assert!(clear["args"]["activity"].is_null());
        assert!(reader.reads.is_empty());
    }

    #[test]
    fn manager_shuts_down_when_disabled() {
        let factory = Arc::new(Mutex::new(AutoPipeState::default()));
        let manager = DiscordPresenceManager::with_client(false, false, move || auto_client(factory));
        manager.publish_base(Some(PresenceSnapshot::Tab {
            tab: AppScreenTab::Home,
        }));
        manager.set_enabled(true);
        manager.set_enabled(false);
        manager.shutdown();
        let manager = DiscordPresenceManager::new(false);
        manager.shutdown();
    }
}
