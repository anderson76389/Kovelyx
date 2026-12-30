//! Shell-side Audio Sync settings and pinned speech recognition model downloader/manager.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use nuvio_net::HttpClient;
use nuvio_player::audiosync::sherpa;
use nuvio_player::audiosync::{
    AsrModelAsset, AsrModelFiles, AsrModelFormat, AudioSamplingMode, AudioSyncSettings,
    DesktopAudioSyncRecognizers, LibmpvSpotReader, RecognizerFiles, SpeechModelState, SubtitleSyncStatus,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::watch;

use crate::api::ApiState;
use crate::auth::{ActiveApi, Shell};

pub const EVENT_AUDIOSYNC_MODEL: &str = "audiosync-model-changed";
const KEY_FALLBACK_ENABLED: &str = "audio_sync_fallback_enabled";
const KEY_SAMPLING_MODE: &str = "audio_sync_sampling_mode";
/// The packages have the sherpa-onnx runtime, a build of one's own does not. `NUVIO_SHERPA_RUNTIME_DIR` is read
/// only in debug builds (RSEC-03); release builds load it from the app's `audiosync-runtime` folder.
const RUNTIME_HELP: &str = if nuvio_player::mpv_ffi::READS_PATH_OVERRIDES {
    "For speech recognition, set NUVIO_SHERPA_RUNTIME_DIR to the absolute path of the \
     sherpa-onnx 1.13.8 lib directory and restart. Voice detection still works."
} else {
    "For speech recognition, install the sherpa-onnx 1.13.8 libraries in the app's \
     audiosync-runtime folder and restart. Voice detection still works."
};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn idle_model_state(downloaded: bool, error: Option<String>) -> SpeechModelState {
    let supported = sherpa::runtime_available();
    SpeechModelState {
        supported,
        size_mb: AsrModelFiles::DOWNLOAD_MB,
        downloaded,
        downloading: false,
        progress: if downloaded { 1.0 } else { 0.0 },
        error: if supported {
            error
        } else {
            Some(RUNTIME_HELP.into())
        },
    }
}

pub struct AudioSyncShell {
    base_dir: PathBuf,
    model_state: Mutex<SpeechModelState>,
    #[allow(dead_code)]
    recognizers: std::sync::Arc<DesktopAudioSyncRecognizers>,
    reader: std::sync::Arc<LibmpvSpotReader>,
    settings_tx: watch::Sender<(bool, bool)>,
    settings: Mutex<AudioSyncSettings>,
}

impl AudioSyncShell {
    pub fn new(data_root: PathBuf, cache_root: PathBuf) -> Self {
        let base_dir = data_root.join("audiosync").join("asr");
        let state = idle_model_state(ready_directory(&base_dir).is_some(), None);
        SubtitleSyncStatus::publish_speech_model(state.clone());
        let files_base = base_dir.clone();
        let ready_base = base_dir.clone();
        let recognizers = std::sync::Arc::new(DesktopAudioSyncRecognizers::new(
            std::sync::Arc::new(move || {
                sherpa::runtime_available() && ready_directory(&ready_base).is_some()
            }),
            std::sync::Arc::new(move || {
                if !sherpa::runtime_available() {
                    return None;
                }
                let (directory, format) = ready_directory(&files_base)?;
                let extension = format.extension();
                Some(RecognizerFiles {
                    encoder: directory
                        .join(format!("encoder.int8.{extension}"))
                        .to_string_lossy()
                        .into_owned(),
                    decoder: directory
                        .join(format!("decoder.int8.{extension}"))
                        .to_string_lossy()
                        .into_owned(),
                    joiner: directory
                        .join(format!("joiner.int8.{extension}"))
                        .to_string_lossy()
                        .into_owned(),
                    tokens: directory
                        .join(AsrModelFiles::TOKENS)
                        .to_string_lossy()
                        .into_owned(),
                    provider: provider(&directory, format),
                })
            }),
        ));
        Self {
            base_dir,
            model_state: Mutex::new(state),
            recognizers,
            reader: std::sync::Arc::new(LibmpvSpotReader::new(cache_root)),
            settings_tx: watch::channel((false, nuvio_player::autosync::Preferences::default().enabled)).0,
            settings: Mutex::new(AudioSyncSettings::default()),
        }
    }

    pub fn recognizers(&self) -> std::sync::Arc<DesktopAudioSyncRecognizers> {
        std::sync::Arc::clone(&self.recognizers)
    }

    pub fn reader(&self) -> std::sync::Arc<LibmpvSpotReader> {
        std::sync::Arc::clone(&self.reader)
    }

    pub fn subscribe_fallback_settings(&self) -> watch::Receiver<(bool, bool)> {
        self.settings_tx.subscribe()
    }

    pub fn settings(&self) -> AudioSyncSettings {
        lock(&self.settings).clone()
    }

    pub fn set_auto_sync_enabled(&self, auto_sync_enabled: bool) {
        let audio = self.settings_tx.borrow().0;
        self.settings_tx.send_replace((audio, auto_sync_enabled));
    }

    pub fn store_settings(&self, settings: AudioSyncSettings, auto_sync_enabled: bool) {
        *lock(&self.settings) = settings.clone();
        self.settings_tx
            .send_replace((settings.fallback_enabled, auto_sync_enabled));
    }

    /// Loads the active profile's persisted AudioSync + AutoSync preferences into the shell and
    /// its watch channel without waiting for the settings page to be opened.
    pub fn sync_from_api(&self, api: &ApiState) {
        let settings = load_settings(api);
        let auto_sync_enabled = crate::api::load_autosync_preferences(api)
            .map(|preferences| preferences.enabled)
            .unwrap_or_else(|_| nuvio_player::autosync::Preferences::default().enabled);
        self.store_settings(settings, auto_sync_enabled);
    }

    fn ort_directory(&self) -> PathBuf {
        self.base_dir.join(AsrModelFiles::ORT_VERSION)
    }

    fn onnx_directory(&self) -> PathBuf {
        self.base_dir.join(AsrModelFiles::ONNX_VERSION)
    }

    fn is_ready(&self) -> bool {
        ready_directory(&self.base_dir).is_some()
    }

    #[allow(dead_code)]
    fn emit_model(&self, app: &AppHandle) {
        let state = lock(&self.model_state).clone();
        let _ = app.emit(EVENT_AUDIOSYNC_MODEL, state);
    }
}

/// Refreshes the AudioSync shell after startup or an active account/profile change.
pub(crate) fn sync_shell_from_api(app: &tauri::AppHandle) {
    use tauri::Manager;
    let shell = app.state::<AudioSyncShell>();
    match app.state::<Shell>().active() {
        Some(api) => shell.sync_from_api(&api),
        None => shell.store_settings(
            AudioSyncSettings::default(),
            nuvio_player::autosync::Preferences::default().enabled,
        ),
    }
}

fn ready_directory(base_dir: &Path) -> Option<(PathBuf, AsrModelFormat)> {
    let ort = base_dir.join(AsrModelFiles::ORT_VERSION);
    if is_complete(&ort, AsrModelFiles::optimized()) {
        return Some((ort, AsrModelFormat::Ort));
    }
    let onnx = base_dir.join(AsrModelFiles::ONNX_VERSION);
    if is_complete(&onnx, AsrModelFiles::legacy()) {
        return Some((onnx, AsrModelFormat::Onnx));
    }
    None
}

fn is_complete(directory: &Path, assets: &[AsrModelAsset]) -> bool {
    assets.iter().all(|asset| {
        directory
            .join(asset.name)
            .metadata()
            .map(|metadata| metadata.is_file() && metadata.len() == asset.size)
            .unwrap_or(false)
    })
}

fn provider(directory: &Path, format: AsrModelFormat) -> String {
    let settings = AsrModelFiles::provider_settings(format, false);
    if settings.is_empty() {
        return "cpu".to_string();
    }
    let config = directory.join("cpu.conf");
    let text = format!("{}\n", settings.join("\n"));
    if std::fs::read_to_string(&config).ok().as_deref() != Some(text.as_str()) {
        let _ = std::fs::write(&config, text);
    }
    format!("cpu:{}", config.to_string_lossy())
}

fn load_settings(api: &ApiState) -> AudioSyncSettings {
    let mut s = AudioSyncSettings::default();
    if let Some(v) = api.get_setting(KEY_FALLBACK_ENABLED).ok().flatten() {
        s.fallback_enabled = v.trim().eq_ignore_ascii_case("true");
    }
    if let Some(v) = api.get_setting(KEY_SAMPLING_MODE).ok().flatten() {
        s.sampling_mode = match v.trim().to_ascii_uppercase().as_str() {
            "HIGH" => AudioSamplingMode::High,
            "OFF" => AudioSamplingMode::Off,
            _ => AudioSamplingMode::Low,
        };
    }
    s.sampling_mode = s.sampling_mode.desktop_normalized();
    s
}

fn save_settings(api: &ApiState, s: &AudioSyncSettings) -> Result<(), String> {
    api.set_setting(
        KEY_FALLBACK_ENABLED,
        if s.fallback_enabled { "true" } else { "false" },
    )
    .map_err(|e| e.to_string())?;
    let mode = match s.sampling_mode.desktop_normalized() {
        AudioSamplingMode::High => "HIGH",
        _ => "LOW",
    };
    api.set_setting(KEY_SAMPLING_MODE, mode)
        .map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSyncUiState {
    pub settings: AudioSyncSettings,
    pub model: SpeechModelState,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSyncSettingsPatch {
    pub fallback_enabled: Option<bool>,
    pub sampling_mode: Option<AudioSamplingMode>,
}

#[tauri::command]
pub async fn audiosync_state_get(
    api: ActiveApi,
    shell: tauri::State<'_, AudioSyncShell>,
) -> Result<AudioSyncUiState, String> {
    let settings = load_settings(&api);
    let auto_sync_enabled = crate::api::load_autosync_preferences(&api)
        .map(|preferences| preferences.enabled)
        .unwrap_or_else(|_| nuvio_player::autosync::Preferences::default().enabled);
    shell.store_settings(settings.clone(), auto_sync_enabled);
    let model = {
        let mut guard = lock(&shell.model_state);
        if !guard.downloading {
            *guard = idle_model_state(shell.is_ready(), guard.error.clone());
            SubtitleSyncStatus::publish_speech_model(guard.clone());
        }
        guard.clone()
    };
    Ok(AudioSyncUiState { settings, model })
}

#[tauri::command]
pub async fn audiosync_settings_update(
    api: ActiveApi,
    shell: tauri::State<'_, AudioSyncShell>,
    patch: AudioSyncSettingsPatch,
) -> Result<AudioSyncUiState, String> {
    let mut settings = load_settings(&api);
    if let Some(v) = patch.fallback_enabled {
        settings.fallback_enabled = v;
    }
    if let Some(v) = patch.sampling_mode {
        settings.sampling_mode = v.desktop_normalized();
    }
    save_settings(&api, &settings)?;
    shell.store_settings(
        settings.clone(),
        crate::api::load_autosync_preferences(&api)
            .map(|preferences| preferences.enabled)
            .unwrap_or_else(|_| nuvio_player::autosync::Preferences::default().enabled),
    );
    Ok(AudioSyncUiState {
        settings,
        model: lock(&shell.model_state).clone(),
    })
}

#[tauri::command]
pub fn audiosync_model_download(
    app: AppHandle,
    shell: tauri::State<'_, AudioSyncShell>,
) -> Result<SpeechModelState, String> {
    let already_ready = shell.is_ready();
    // This command can also be invoked outside the settings page. Check the ELF ABI
    // before acquiring a client or downloading a model that could never be used.
    #[cfg(target_os = "linux")]
    if let Err(error) = sherpa::runtime_api() {
        log::warn!("AudioSync runtime unavailable: {error}");
        let state = idle_model_state(already_ready, None);
        *lock(&shell.model_state) = state.clone();
        SubtitleSyncStatus::publish_speech_model(state);
        shell.emit_model(&app);
        return Err(RUNTIME_HELP.into());
    }
    {
        let mut guard = lock(&shell.model_state);
        if guard.downloading {
            return Ok(guard.clone());
        }
        if already_ready {
            guard.downloaded = true;
            guard.progress = 1.0;
            guard.error = None;
            let state = guard.clone();
            SubtitleSyncStatus::publish_speech_model(state.clone());
            drop(guard);
            shell.emit_model(&app);
            return Ok(state);
        }
        guard.downloading = true;
        guard.progress = 0.0;
        guard.error = None;
        SubtitleSyncStatus::publish_speech_model(guard.clone());
    }
    shell.emit_model(&app);

    let http = app
        .state::<Shell>()
        .active()
        .map(|active| active.addon_client().http().clone())
        .ok_or_else(|| {
            let mut guard = lock(&shell.model_state);
            guard.downloading = false;
            guard.error = Some("No active HTTP client".to_string());
            let state = guard.clone();
            SubtitleSyncStatus::publish_speech_model(state);
            drop(guard);
            shell.emit_model(&app);
            "No active HTTP client".to_string()
        })?;

    let base_dir = shell.base_dir.clone();
    let app_bg = app.clone();
    tauri::async_runtime::spawn(async move {
        let result = download_model(&http, &app_bg, &base_dir).await;
        let state_shell = app_bg.state::<AudioSyncShell>();
        {
            let mut guard = lock(&state_shell.model_state);
            guard.downloaded = ready_directory(&base_dir).is_some();
            guard.downloading = false;
            guard.progress = if guard.downloaded { 1.0 } else { 0.0 };
            guard.error = result.err();
            let state = guard.clone();
            SubtitleSyncStatus::publish_speech_model(state);
        }
        state_shell.emit_model(&app_bg);
    });

    Ok(lock(&shell.model_state).clone())
}

#[tauri::command]
pub fn audiosync_model_delete(
    app: AppHandle,
    shell: tauri::State<'_, AudioSyncShell>,
) -> Result<SpeechModelState, String> {
    if lock(&shell.model_state).downloading {
        return Err("Cannot delete model while downloading.".into());
    }
    if shell.ort_directory().exists() {
        let _ = std::fs::remove_dir_all(shell.ort_directory());
    }
    if shell.onnx_directory().exists() {
        let _ = std::fs::remove_dir_all(shell.onnx_directory());
    }
    let next = {
        let mut guard = lock(&shell.model_state);
        *guard = idle_model_state(false, None);
        let state = guard.clone();
        SubtitleSyncStatus::publish_speech_model(state.clone());
        state
    };
    shell.emit_model(&app);
    Ok(next)
}

async fn download_model(http: &HttpClient, app: &AppHandle, base_dir: &Path) -> Result<(), String> {
    if ready_directory(base_dir).is_some() {
        return Ok(());
    }
    publish_progress(app, 0.0);
    let ort_failure = download_all(
        http,
        app,
        &base_dir.join(AsrModelFiles::ORT_VERSION),
        AsrModelFiles::optimized(),
        |name| format!("{}{name}", AsrModelFiles::ORT_DOWNLOAD),
    )
    .await;
    if ort_failure.is_none() {
        return Ok(());
    }
    log::warn!(
        "optimized speech model unavailable ({}); downloading the upstream ONNX model",
        ort_failure.as_deref().unwrap_or("")
    );
    let onnx_failure = download_all(
        http,
        app,
        &base_dir.join(AsrModelFiles::ONNX_VERSION),
        AsrModelFiles::legacy(),
        |name| {
            let upstream = AsrModelFiles::ONNX_UPSTREAM_NAMES
                .iter()
                .find(|(local, _)| *local == name)
                .map(|(_, upstream)| *upstream)
                .unwrap_or(name);
            format!("{}{upstream}", AsrModelFiles::ONNX_DOWNLOAD)
        },
    )
    .await;
    if onnx_failure.is_none() {
        return Ok(());
    }
    let errors: Vec<String> = [ort_failure, onnx_failure].into_iter().flatten().collect();
    Err(errors.join("; "))
}

fn publish_progress(app: &AppHandle, progress: f32) {
    let shell = app.state::<AudioSyncShell>();
    {
        let mut guard = lock(&shell.model_state);
        guard.progress = progress.clamp(0.0, 1.0);
        guard.downloaded = shell.is_ready();
        guard.error = None;
        SubtitleSyncStatus::publish_speech_model(guard.clone());
    }
    shell.emit_model(app);
}

async fn download_all(
    http: &HttpClient,
    app: &AppHandle,
    directory: &Path,
    assets: &[AsrModelAsset],
    url: impl Fn(&str) -> String,
) -> Option<String> {
    if !directory.is_dir() && std::fs::create_dir_all(directory).is_err() {
        return Some("could not create model directory".to_string());
    }
    let total_bytes = assets.iter().map(|asset| asset.size).sum::<u64>().max(1);
    let mut done_bytes = 0u64;
    for asset in assets {
        let file = directory.join(asset.name);
        let complete = file
            .metadata()
            .map(|metadata| metadata.is_file() && metadata.len() == asset.size)
            .unwrap_or(false);
        if !complete {
            let base = done_bytes;
            if let Some(error) = fetch(http, app, &url(asset.name), directory, asset, total_bytes, base).await
            {
                return Some(error);
            }
        }
        done_bytes += asset.size;
    }
    if is_complete(directory, assets) {
        None
    } else {
        Some("downloaded files are incomplete".to_string())
    }
}

async fn fetch(
    http: &HttpClient,
    app: &AppHandle,
    url: &str,
    directory: &Path,
    asset: &AsrModelAsset,
    total_bytes: u64,
    base_bytes: u64,
) -> Option<String> {
    let target = directory.join(asset.name);
    let partial = directory.join(format!("{}.part", asset.name));
    let mut last_report = 0u64;
    let result = async {
        http.download_to_file(url, &partial, asset.size as usize, |bytes| {
            if bytes - last_report >= 512 * 1024 {
                last_report = bytes;
                publish_progress(
                    app,
                    ((base_bytes + bytes) as f32 / total_bytes as f32).clamp(0.0, 1.0),
                );
            }
        })
        .await
        .map_err(|error| error.to_string())?;
        let metadata = std::fs::metadata(&partial).map_err(|error| error.to_string())?;
        if metadata.len() != asset.size {
            return Err(format!("Model file size {} != {}", metadata.len(), asset.size));
        }
        let mut file = std::fs::File::open(&partial).map_err(|error| error.to_string())?;
        let mut digest = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = std::io::Read::read(&mut file, &mut buffer).map_err(|error| error.to_string())?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
        }
        let hash = format!("{:x}", digest.finalize());
        if hash != asset.sha256 {
            return Err("Model file checksum mismatch".to_string());
        }
        if target.exists() {
            let _ = std::fs::remove_file(&target);
        }
        std::fs::rename(&partial, &target).map_err(|_| "Could not save model file".to_string())?;
        publish_progress(
            app,
            ((base_bytes + asset.size) as f32 / total_bytes as f32).clamp(0.0, 1.0),
        );
        Ok::<(), String>(())
    }
    .await;
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    if let Err(message) = result {
        log::warn!(
            "model download failed for {}: {}",
            nuvio_net::redact_url(url),
            nuvio_net::redact_text(&message)
        );
        return Some(message);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_net::{HttpClient, ImageCache, NetConfig};
    use nuvio_storage::Database;
    use std::sync::Arc;

    fn state(root: &std::path::Path) -> ApiState {
        let database = Arc::new(Database::open(&root.join("nuvio.db")).unwrap());
        let http = HttpClient::new(NetConfig::default()).unwrap();
        let images = ImageCache::new(http.clone(), root.join("images"), 1024).unwrap();
        ApiState::new(database, http, images)
    }

    #[test]
    fn startup_hook_loads_persisted_audiosync_settings_and_auto_sync_flag() {
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        api.set_setting(KEY_FALLBACK_ENABLED, "true").unwrap();
        api.set_setting(nuvio_player::autosync::Preferences::ENABLED_KEY, "false")
            .unwrap();
        let shell = AudioSyncShell::new(dir.path().join("data"), dir.path().join("cache"));
        let rx = shell.subscribe_fallback_settings();
        assert!(!shell.settings().fallback_enabled);
        assert_eq!(
            *rx.borrow(),
            (false, nuvio_player::autosync::Preferences::default().enabled)
        );
        shell.sync_from_api(&api);
        assert!(shell.settings().fallback_enabled);
        assert_eq!(*rx.borrow(), (true, false));
    }
}
