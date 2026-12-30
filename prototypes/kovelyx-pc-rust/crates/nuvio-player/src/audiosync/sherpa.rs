//! Hand-written minimal FFI for the sherpa-onnx v1.13.8 offline C API and the
//! desktop speech recognizer (\`DesktopSpeechRecognizer.kt\`).

use std::ffi::{CStr, CString, c_char, c_int};
use std::path::PathBuf;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use libloading::Library;

use crate::audiosync::asr::{AsrTokens, SpeechToText};
use crate::audiosync::spot::AudioSyncRecognizers;

/// ABI version supported by the hand-written C API bindings.
pub const RUNTIME_VERSION: &str = "1.13.8";

/// Windows archive supplying this ABI. Packaging must use these exact pins.
/// The installer stages and verifies it; Cargo does not download the runtime.
pub const WINDOWS_RUNTIME_URL: &str =
    "https://github.com/k2-fsa/sherpa-onnx/releases/download/v1.13.8/sherpa-onnx-v1.13.8-win-x64-shared-MT-Release-no-tts-lib.tar.bz2";
pub const WINDOWS_RUNTIME_SHA256: &str =
    "a1253e665c4f236119c443c8932a8acfca32a546c78c05962d483c9a0eae21b7";

const SPEECH_SAMPLE_RATE: i32 = 16_000;
const KEEP_AFTER_LAST_USE: Duration = Duration::from_secs(3 * 60);

#[repr(C)]
pub struct SherpaOnnxOfflineRecognizer {
    _private: [u8; 0],
}
#[repr(C)]
pub struct SherpaOnnxOfflineStream {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxFeatureConfig {
    pub sample_rate: c_int,
    pub feature_dim: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineTransducerModelConfig {
    pub encoder: *const c_char,
    pub decoder: *const c_char,
    pub joiner: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineParaformerModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineNemoEncDecCtcModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineWhisperModelConfig {
    pub encoder: *const c_char,
    pub decoder: *const c_char,
    pub language: *const c_char,
    pub task: *const c_char,
    pub tail_paddings: c_int,
    pub enable_token_timestamps: c_int,
    pub enable_segment_timestamps: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineTdnnModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineSenseVoiceModelConfig {
    pub model: *const c_char,
    pub language: *const c_char,
    pub use_itn: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineMoonshineModelConfig {
    pub preprocessor: *const c_char,
    pub encoder: *const c_char,
    pub uncached_decoder: *const c_char,
    pub cached_decoder: *const c_char,
    pub merged_decoder: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineFireRedAsrModelConfig {
    pub encoder: *const c_char,
    pub decoder: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineDolphinModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineZipformerCtcModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineCanaryModelConfig {
    pub encoder: *const c_char,
    pub decoder: *const c_char,
    pub src_lang: *const c_char,
    pub tgt_lang: *const c_char,
    pub use_pnc: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineWenetCtcModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineOmnilingualAsrCtcModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineMedAsrCtcModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineFunASRNanoModelConfig {
    pub encoder_adaptor: *const c_char,
    pub llm: *const c_char,
    pub embedding: *const c_char,
    pub tokenizer: *const c_char,
    pub system_prompt: *const c_char,
    pub user_prompt: *const c_char,
    pub max_new_tokens: c_int,
    pub temperature: f32,
    pub top_p: f32,
    pub seed: c_int,
    pub language: *const c_char,
    pub itn: c_int,
    pub hotwords: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineFireRedAsrCtcModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineQwen3ASRModelConfig {
    pub conv_frontend: *const c_char,
    pub encoder: *const c_char,
    pub decoder: *const c_char,
    pub tokenizer: *const c_char,
    pub max_total_len: c_int,
    pub max_new_tokens: c_int,
    pub temperature: f32,
    pub top_p: f32,
    pub seed: c_int,
    pub hotwords: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineCohereTranscribeModelConfig {
    pub encoder: *const c_char,
    pub decoder: *const c_char,
    pub language: *const c_char,
    pub use_punct: c_int,
    pub use_itn: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineModelConfig {
    pub transducer: SherpaOnnxOfflineTransducerModelConfig,
    pub paraformer: SherpaOnnxOfflineParaformerModelConfig,
    pub nemo_ctc: SherpaOnnxOfflineNemoEncDecCtcModelConfig,
    pub whisper: SherpaOnnxOfflineWhisperModelConfig,
    pub tdnn: SherpaOnnxOfflineTdnnModelConfig,
    pub tokens: *const c_char,
    pub num_threads: c_int,
    pub debug: c_int,
    pub provider: *const c_char,
    pub model_type: *const c_char,
    pub modeling_unit: *const c_char,
    pub bpe_vocab: *const c_char,
    pub telespeech_ctc: *const c_char,
    pub sense_voice: SherpaOnnxOfflineSenseVoiceModelConfig,
    pub moonshine: SherpaOnnxOfflineMoonshineModelConfig,
    pub fire_red_asr: SherpaOnnxOfflineFireRedAsrModelConfig,
    pub dolphin: SherpaOnnxOfflineDolphinModelConfig,
    pub zipformer_ctc: SherpaOnnxOfflineZipformerCtcModelConfig,
    pub canary: SherpaOnnxOfflineCanaryModelConfig,
    pub wenet_ctc: SherpaOnnxOfflineWenetCtcModelConfig,
    pub omnilingual: SherpaOnnxOfflineOmnilingualAsrCtcModelConfig,
    pub medasr: SherpaOnnxOfflineMedAsrCtcModelConfig,
    pub funasr_nano: SherpaOnnxOfflineFunASRNanoModelConfig,
    pub fire_red_asr_ctc: SherpaOnnxOfflineFireRedAsrCtcModelConfig,
    pub qwen3_asr: SherpaOnnxOfflineQwen3ASRModelConfig,
    pub cohere_transcribe: SherpaOnnxOfflineCohereTranscribeModelConfig,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineLMConfig {
    pub model: *const c_char,
    pub scale: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxHomophoneReplacerConfig {
    pub dict_dir: *const c_char,
    pub lexicon: *const c_char,
    pub rule_fsts: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineRecognizerConfig {
    pub feat_config: SherpaOnnxFeatureConfig,
    pub model_config: SherpaOnnxOfflineModelConfig,
    pub lm_config: SherpaOnnxOfflineLMConfig,
    pub decoding_method: *const c_char,
    pub max_active_paths: c_int,
    pub hotwords_file: *const c_char,
    pub hotwords_score: f32,
    pub rule_fsts: *const c_char,
    pub rule_fars: *const c_char,
    pub blank_penalty: f32,
    pub hr: SherpaOnnxHomophoneReplacerConfig,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SherpaOnnxOfflineRecognizerResult {
    pub text: *const c_char,
    pub timestamps: *const f32,
    pub count: c_int,
    pub tokens: *const c_char,
    pub tokens_arr: *const *const c_char,
    pub json: *const c_char,
    pub lang: *const c_char,
    pub emotion: *const c_char,
    pub event: *const c_char,
    pub durations: *const f32,
    pub ys_log_probs: *const f32,
    pub segment_timestamps: *const f32,
    pub segment_durations: *const f32,
    pub segment_texts: *const c_char,
    pub segment_texts_arr: *const *const c_char,
    pub segment_count: c_int,
}

type CreateOfflineRecognizerFn =
    unsafe extern "C" fn(*const SherpaOnnxOfflineRecognizerConfig) -> *const SherpaOnnxOfflineRecognizer;
type DestroyOfflineRecognizerFn = unsafe extern "C" fn(*const SherpaOnnxOfflineRecognizer);
type CreateOfflineStreamFn =
    unsafe extern "C" fn(*const SherpaOnnxOfflineRecognizer) -> *const SherpaOnnxOfflineStream;
type DestroyOfflineStreamFn = unsafe extern "C" fn(*const SherpaOnnxOfflineStream);
type AcceptWaveformOfflineFn = unsafe extern "C" fn(*const SherpaOnnxOfflineStream, c_int, *const f32, c_int);
type DecodeOfflineStreamFn =
    unsafe extern "C" fn(*const SherpaOnnxOfflineRecognizer, *const SherpaOnnxOfflineStream);
type GetOfflineStreamResultFn =
    unsafe extern "C" fn(*const SherpaOnnxOfflineStream) -> *const SherpaOnnxOfflineRecognizerResult;
type DestroyOfflineRecognizerResultFn = unsafe extern "C" fn(*const SherpaOnnxOfflineRecognizerResult);

pub struct SherpaApi {
    _libraries: Vec<Library>,
    create_offline_recognizer: CreateOfflineRecognizerFn,
    destroy_offline_recognizer: DestroyOfflineRecognizerFn,
    create_offline_stream: CreateOfflineStreamFn,
    destroy_offline_stream: DestroyOfflineStreamFn,
    accept_waveform_offline: AcceptWaveformOfflineFn,
    decode_offline_stream: DecodeOfflineStreamFn,
    get_offline_stream_result: GetOfflineStreamResultFn,
    destroy_offline_recognizer_result: DestroyOfflineRecognizerResultFn,
}

static API: OnceLock<Result<SherpaApi, String>> = OnceLock::new();
static RUNTIME_DIR: OnceLock<PathBuf> = OnceLock::new();

#[cfg(target_os = "linux")]
const C_API: &str = "libsherpa-onnx-c-api.so";
#[cfg(target_os = "linux")]
const DEPENDENCIES: &[&str] = &["libonnxruntime.so"];
#[cfg(target_os = "macos")]
const C_API: &str = "libsherpa-onnx-c-api.dylib";
#[cfg(target_os = "macos")]
const DEPENDENCIES: &[&str] = &["libonnxruntime.dylib"];
#[cfg(windows)]
const C_API: &str = "sherpa-onnx-c-api.dll";
#[cfg(windows)]
const DEPENDENCIES: &[&str] = &["onnxruntime.dll", "onnxruntime_providers_shared.dll"];

pub fn configure_runtime_dir(dir: PathBuf) {
    if dir.join(C_API).is_file() {
        let _ = RUNTIME_DIR.set(dir);
    }
}

/// Debug-only override of the Linux and macOS sherpa-onnx runtime directory. It loads native libraries
/// into the app, so release builds ignore it like `NUVIO_LIBMPV_PATH` (RSEC-03) and use only the
/// packaged `audiosync-runtime` directory ([`configure_runtime_dir`]).
#[cfg(not(windows))]
pub const RUNTIME_DIR_ENV: &str = "NUVIO_SHERPA_RUNTIME_DIR";

#[cfg(not(windows))]
fn runtime_dir_override() -> Option<PathBuf> {
    crate::mpv_ffi::path_override(crate::mpv_ffi::READS_PATH_OVERRIDES, RUNTIME_DIR_ENV)
}

#[cfg(not(windows))]
fn runtime_library_dir() -> Result<PathBuf, String> {
    // Like the packaged resource path, the explicit override must identify a trusted
    // directory, never a relative path resolved against the process working directory.
    let dir = runtime_dir_override()
        .or_else(|| RUNTIME_DIR.get().cloned())
        .ok_or("AudioSync runtime not configured")?;
    check_runtime_dir(dir)
}

#[cfg(not(windows))]
fn check_runtime_dir(dir: PathBuf) -> Result<PathBuf, String> {
    if !dir.is_absolute() {
        return Err(format!("{RUNTIME_DIR_ENV} must be an absolute path"));
    }
    for &file in DEPENDENCIES.iter().chain([&C_API]) {
        if !dir.join(file).is_file() {
            return Err(format!("missing {file} in {}", dir.display()));
        }
    }
    Ok(dir)
}

/// Check the optional files of Linux and macOS without mapping the ASR libraries on every startup.
/// Once loaded, retain any ABI or dependency failure until restart.
pub fn runtime_available() -> bool {
    #[cfg(not(windows))]
    {
        API.get()
            .map_or_else(|| runtime_library_dir().is_ok(), Result::is_ok)
    }
    #[cfg(windows)]
    {
        true
    }
}

#[cfg(windows)]
fn runtime_library_dir() -> Result<PathBuf, String> {
    if let Some(dir) = RUNTIME_DIR.get() {
        return Ok(dir.clone());
    }
    Ok(std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
        .unwrap_or_default())
}

unsafe fn symbol<T: Copy>(library: &Library, name: &[u8]) -> Result<T, String> {
    unsafe { library.get::<T>(name) }
        .map(|symbol| *symbol)
        .map_err(|error| error.to_string())
}

fn load_api() -> Result<SherpaApi, String> {
    let dir = runtime_library_dir()?;
    let load = |name: &str| -> Result<Library, String> {
        let path = dir.join(name);
        if !path.is_file() {
            return Err(format!("missing {}", path.display()));
        }
        unsafe { Library::new(&path) }.map_err(|error| format!("{}: {error}", path.display()))
    };
    let mut libraries = Vec::with_capacity(DEPENDENCIES.len() + 1);
    for name in DEPENDENCIES {
        libraries.push(load(name)?);
    }
    let c_api = load(C_API)?;
    #[cfg(not(windows))]
    {
        // The hand-written repr(C) layouts above are specific to this version.
        // Unlike the checked Windows bundle, these libraries can be user supplied.
        let version: unsafe extern "C" fn() -> *const c_char =
            unsafe { symbol(&c_api, b"SherpaOnnxGetVersionStr\0") }?;
        let version = unsafe { version() };
        if version.is_null()
            || unsafe { CStr::from_ptr(version) }.to_bytes() != RUNTIME_VERSION.as_bytes()
        {
            return Err(format!("AudioSync requires sherpa-onnx {RUNTIME_VERSION}"));
        }
    }
    let create_offline_recognizer = unsafe { symbol(&c_api, b"SherpaOnnxCreateOfflineRecognizer\0") }?;
    let destroy_offline_recognizer = unsafe { symbol(&c_api, b"SherpaOnnxDestroyOfflineRecognizer\0") }?;
    let create_offline_stream = unsafe { symbol(&c_api, b"SherpaOnnxCreateOfflineStream\0") }?;
    let destroy_offline_stream = unsafe { symbol(&c_api, b"SherpaOnnxDestroyOfflineStream\0") }?;
    let accept_waveform_offline = unsafe { symbol(&c_api, b"SherpaOnnxAcceptWaveformOffline\0") }?;
    let decode_offline_stream = unsafe { symbol(&c_api, b"SherpaOnnxDecodeOfflineStream\0") }?;
    let get_offline_stream_result = unsafe { symbol(&c_api, b"SherpaOnnxGetOfflineStreamResult\0") }?;
    let destroy_offline_recognizer_result =
        unsafe { symbol(&c_api, b"SherpaOnnxDestroyOfflineRecognizerResult\0") }?;
    libraries.push(c_api);
    Ok(SherpaApi {
        _libraries: libraries,
        create_offline_recognizer,
        destroy_offline_recognizer,
        create_offline_stream,
        destroy_offline_stream,
        accept_waveform_offline,
        decode_offline_stream,
        get_offline_stream_result,
        destroy_offline_recognizer_result,
    })
}

pub fn runtime_api() -> Result<&'static SherpaApi, &'static String> {
    API.get_or_init(load_api).as_ref()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, Clone)]
pub struct RecognizerFiles {
    pub encoder: String,
    pub decoder: String,
    pub joiner: String,
    pub tokens: String,
    pub provider: String,
}

struct RecognizerPtr(*const SherpaOnnxOfflineRecognizer);
unsafe impl Send for RecognizerPtr {}

pub struct DesktopSpeechToText {
    api: &'static SherpaApi,
    recognizer: Mutex<Option<RecognizerPtr>>,
}

impl DesktopSpeechToText {
    pub fn new(files: &RecognizerFiles, threads: usize) -> Result<Self, String> {
        let api = runtime_api().map_err(|error| (*error).clone())?;
        let encoder = CString::new(files.encoder.as_str()).map_err(|error| error.to_string())?;
        let decoder = CString::new(files.decoder.as_str()).map_err(|error| error.to_string())?;
        let joiner = CString::new(files.joiner.as_str()).map_err(|error| error.to_string())?;
        let tokens = CString::new(files.tokens.as_str()).map_err(|error| error.to_string())?;
        let provider = CString::new(files.provider.as_str()).map_err(|error| error.to_string())?;
        let model_type = CString::new("transducer").expect("static");
        let decoding = CString::new("greedy_search").expect("static");
        let mut config: SherpaOnnxOfflineRecognizerConfig = unsafe { std::mem::zeroed() };
        config.feat_config.sample_rate = SPEECH_SAMPLE_RATE;
        config.feat_config.feature_dim = 80;
        config.model_config.transducer.encoder = encoder.as_ptr();
        config.model_config.transducer.decoder = decoder.as_ptr();
        config.model_config.transducer.joiner = joiner.as_ptr();
        config.model_config.tokens = tokens.as_ptr();
        config.model_config.num_threads = threads as c_int;
        config.model_config.provider = provider.as_ptr();
        config.model_config.model_type = model_type.as_ptr();
        config.decoding_method = decoding.as_ptr();
        let recognizer = unsafe { (api.create_offline_recognizer)(&config) };
        if recognizer.is_null() {
            return Err("failed to create speech recognizer".to_string());
        }
        Ok(Self {
            api,
            recognizer: Mutex::new(Some(RecognizerPtr(recognizer))),
        })
    }

    pub fn transcribe(&self, samples: &[f32]) -> Result<Vec<(f64, String)>, String> {
        if samples.is_empty() {
            return Ok(Vec::new());
        }
        let guard = lock(&self.recognizer);
        let Some(RecognizerPtr(recognizer)) = *guard else {
            return Err("speech recognizer is closed".to_string());
        };
        let api = self.api;
        let stream = unsafe { (api.create_offline_stream)(recognizer) };
        if stream.is_null() {
            return Err("failed to create speech stream".to_string());
        }
        let result = unsafe {
            (api.accept_waveform_offline)(
                stream,
                SPEECH_SAMPLE_RATE,
                samples.as_ptr(),
                samples.len() as c_int,
            );
            (api.decode_offline_stream)(recognizer, stream);
            let result = (api.get_offline_stream_result)(stream);
            if result.is_null() {
                Err("failed to read speech result".to_string())
            } else {
                let count = (*result).count.max(0) as usize;
                let mut tokens = Vec::with_capacity(count);
                if !(*result).tokens_arr.is_null() {
                    for index in 0..count {
                        let token = *(*result).tokens_arr.add(index);
                        tokens.push(if token.is_null() {
                            String::new()
                        } else {
                            CStr::from_ptr(token).to_string_lossy().into_owned()
                        });
                    }
                }
                let mut timestamps = vec![0.0f64; count];
                if !(*result).timestamps.is_null() {
                    for (index, timestamp) in timestamps.iter_mut().enumerate() {
                        *timestamp = *(*result).timestamps.add(index) as f64;
                    }
                }
                (api.destroy_offline_recognizer_result)(result);
                Ok(AsrTokens::merge(&tokens, &timestamps))
            }
        };
        unsafe { (api.destroy_offline_stream)(stream) };
        result
    }

    pub fn close(&self) {
        let mut guard = lock(&self.recognizer);
        if let Some(RecognizerPtr(recognizer)) = guard.take() {
            unsafe { (self.api.destroy_offline_recognizer)(recognizer) };
        }
    }

    pub fn speech_to_text(self: &Arc<Self>) -> SpeechToText {
        let this = Arc::clone(self);
        Arc::new(move |samples: &[f32]| this.transcribe(samples))
    }
}

impl Drop for DesktopSpeechToText {
    fn drop(&mut self) {
        self.close();
    }
}

struct SharedState {
    recognizer: Option<Arc<DesktopSpeechToText>>,
    users: usize,
}

enum SchedulerMsg {
    Schedule(Instant),
    Cancel,
}

pub struct DesktopSharedRecognizer {
    files: Arc<dyn Fn() -> Option<RecognizerFiles> + Send + Sync>,
    state: Arc<Mutex<SharedState>>,
    scheduler: Sender<SchedulerMsg>,
}

impl DesktopSharedRecognizer {
    pub fn new(files: Arc<dyn Fn() -> Option<RecognizerFiles> + Send + Sync>) -> Self {
        let state = Arc::new(Mutex::new(SharedState {
            recognizer: None,
            users: 0,
        }));
        let (sender, receiver) = channel::<SchedulerMsg>();
        let thread_state = Arc::clone(&state);
        if let Err(error) = std::thread::Builder::new()
            .name("NuvioAsrRelease".to_string())
            .spawn(move || {
                let mut pending: Option<Instant> = None;
                loop {
                    let message = if let Some(deadline) = pending {
                        let remaining = deadline.saturating_duration_since(Instant::now());
                        match receiver.recv_timeout(remaining) {
                            Ok(message) => Some(message),
                            Err(RecvTimeoutError::Timeout) => {
                                pending = None;
                                let mut state = lock(&thread_state);
                                if state.users == 0
                                    && let Some(recognizer) = state.recognizer.take()
                                {
                                    recognizer.close();
                                    log::info!("AudioSync speech recognizer released after idle timeout");
                                }
                                None
                            }
                            Err(RecvTimeoutError::Disconnected) => break,
                        }
                    } else {
                        match receiver.recv() {
                            Ok(message) => Some(message),
                            Err(_) => break,
                        }
                    };
                    match message {
                        Some(SchedulerMsg::Schedule(deadline)) => pending = Some(deadline),
                        Some(SchedulerMsg::Cancel) => pending = None,
                        None => {}
                    }
                }
            })
        {
            log::warn!("AudioSync recognizer release scheduler could not start: {error}");
        }
        Self {
            files,
            state,
            scheduler: sender,
        }
    }

    pub fn acquire(&self) -> Result<Option<SpeechToText>, String> {
        if self.scheduler.send(SchedulerMsg::Cancel).is_err() {
            log::warn!("AudioSync recognizer release scheduler is not running");
        }
        let mut state = lock(&self.state);
        if state.recognizer.is_none() {
            let Some(files) = (self.files)() else {
                return Ok(None);
            };
            let threads = std::thread::available_parallelism()
                .map(|count| count.get())
                .unwrap_or(2)
                / 2;
            let threads = threads.clamp(1, 4);
            let recognizer = DesktopSpeechToText::new(&files, threads)?;
            state.recognizer = Some(Arc::new(recognizer));
        }
        state.users += 1;
        let recognizer = Arc::clone(state.recognizer.as_ref().expect("recognizer"));
        Ok(Some(recognizer.speech_to_text()))
    }

    pub fn release(&self) {
        let mut state = lock(&self.state);
        if state.users == 0 {
            return;
        }
        state.users -= 1;
        if state.users > 0 {
            return;
        }
        if self
            .scheduler
            .send(SchedulerMsg::Schedule(Instant::now() + KEEP_AFTER_LAST_USE))
            .is_err()
        {
            log::warn!("AudioSync recognizer release scheduler is not running");
        }
    }
}

pub struct DesktopAudioSyncRecognizers {
    shared: Arc<DesktopSharedRecognizer>,
    is_model_ready: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl DesktopAudioSyncRecognizers {
    pub fn new(
        is_model_ready: Arc<dyn Fn() -> bool + Send + Sync>,
        files: Arc<dyn Fn() -> Option<RecognizerFiles> + Send + Sync>,
    ) -> Self {
        Self {
            shared: Arc::new(DesktopSharedRecognizer::new(files)),
            is_model_ready,
        }
    }
}

impl AudioSyncRecognizers for DesktopAudioSyncRecognizers {
    fn is_model_ready(&self) -> bool {
        (self.is_model_ready)()
    }
    fn acquire(&self) -> Result<Option<SpeechToText>, String> {
        self.shared.acquire()
    }
    fn release(&self) {
        self.shared.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn requires_absolute_complete_runtime() {
        let relative = check_runtime_dir(PathBuf::from("audiosync-runtime")).unwrap_err();
        assert!(relative.contains("absolute"));
        let missing = check_runtime_dir(PathBuf::from("/dev/null/audiosync")).unwrap_err();
        assert!(missing.contains("libonnxruntime."));
    }

    #[cfg(all(unix, target_pointer_width = "64"))]
    #[test]
    fn unix_64_bit_layout_matches_sherpa_1_13_8_c_header() {
        use std::mem::{offset_of, size_of};
        assert_eq!(size_of::<SherpaOnnxOfflineModelConfig>(), 504);
        assert_eq!(size_of::<SherpaOnnxOfflineRecognizerConfig>(), 608);
        assert_eq!(size_of::<SherpaOnnxOfflineRecognizerResult>(), 128);
        assert_eq!(offset_of!(SherpaOnnxOfflineModelConfig, tokens), 96);
        assert_eq!(offset_of!(SherpaOnnxOfflineModelConfig, provider), 112);
        assert_eq!(
            offset_of!(SherpaOnnxOfflineRecognizerConfig, decoding_method),
            528
        );
        assert_eq!(offset_of!(SherpaOnnxOfflineRecognizerResult, tokens_arr), 32);
    }

    #[cfg(not(windows))]
    #[test]
    #[ignore = "set NUVIO_SHERPA_RUNTIME_DIR to the trusted sherpa-onnx 1.13.8 lib directory"]
    fn given_runtime_loads_offline_symbols() {
        assert!(runtime_dir_override().is_some());
        let api = runtime_api();
        assert!(api.is_ok(), "{:?}", api.err());
        assert!(runtime_available());
        assert_invalid_model_paths();
    }

    #[cfg(windows)]
    #[test]
    fn runtime_loads_offline_symbols() {
        let api = runtime_api();
        assert!(api.is_ok(), "{:?}", api.err());
    }

    #[cfg(windows)]
    #[test]
    fn invalid_model_paths_do_not_create_a_recognizer() {
        if runtime_api().is_ok() {
            assert_invalid_model_paths();
        }
    }

    fn assert_invalid_model_paths() {
        let files = RecognizerFiles {
            encoder: "missing-encoder.onnx".to_string(),
            decoder: "missing-decoder.onnx".to_string(),
            joiner: "missing-joiner.onnx".to_string(),
            tokens: "missing-tokens.txt".to_string(),
            provider: "cpu".to_string(),
        };
        assert!(DesktopSpeechToText::new(&files, 1).is_err());
    }
}
