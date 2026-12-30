//! Safe dynamic bindings to the libmpv client API (`client.h`, API 2.x).
//!
//! The library is loaded at runtime with `libloading` (`libmpv-2.dll`, `libmpv.2.dylib`,
//! `libmpv.so.2`) exactly once per process, like `MpvApi` in `player_bridge.cpp`.

use std::ffi::{CStr, CString, c_char, c_double, c_int, c_ulong, c_void};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Mutex, OnceLock, PoisonError};

use libloading::Library;
use nuvio_core::PlayerError;

/// Environment variable that overrides the libmpv location (absolute path to the library). Read
/// only by debug builds ([`libmpv_path_override`]).
pub const LIBMPV_PATH_ENV: &str = "NUVIO_LIBMPV_PATH";

/// Whether this build reads native library paths from the environment: debug builds only (fix
/// review RSEC-03), so a stray or planted variable never loads a library into a release build.
pub const READS_PATH_OVERRIDES: bool = cfg!(debug_assertions);

/// `NUVIO_LIBMPV_PATH` when this build reads path overrides ([`READS_PATH_OVERRIDES`]).
pub fn libmpv_path_override() -> Option<PathBuf> {
    path_override(READS_PATH_OVERRIDES, LIBMPV_PATH_ENV)
}

/// The path in the environment variable `name` when `reads_overrides`, otherwise `None`.
pub fn path_override(reads_overrides: bool, name: &str) -> Option<PathBuf> {
    if !reads_overrides {
        return None;
    }
    std::env::var_os(name).map(PathBuf::from)
}

pub const MPV_FORMAT_NONE: c_int = 0;
pub const MPV_FORMAT_STRING: c_int = 1;
pub const MPV_FORMAT_OSD_STRING: c_int = 2;
pub const MPV_FORMAT_FLAG: c_int = 3;
pub const MPV_FORMAT_INT64: c_int = 4;
pub const MPV_FORMAT_DOUBLE: c_int = 5;

pub const MPV_EVENT_NONE: c_int = 0;
pub const MPV_EVENT_SHUTDOWN: c_int = 1;
pub const MPV_EVENT_LOG_MESSAGE: c_int = 2;
pub const MPV_EVENT_COMMAND_REPLY: c_int = 5;
pub const MPV_EVENT_START_FILE: c_int = 6;
pub const MPV_EVENT_END_FILE: c_int = 7;
pub const MPV_EVENT_FILE_LOADED: c_int = 8;
pub const MPV_EVENT_VIDEO_RECONFIG: c_int = 17;
pub const MPV_EVENT_AUDIO_RECONFIG: c_int = 18;
pub const MPV_EVENT_SEEK: c_int = 20;
pub const MPV_EVENT_PLAYBACK_RESTART: c_int = 21;
pub const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;

pub const MPV_END_FILE_REASON_EOF: c_int = 0;
pub const MPV_END_FILE_REASON_STOP: c_int = 2;
pub const MPV_END_FILE_REASON_QUIT: c_int = 3;
pub const MPV_END_FILE_REASON_ERROR: c_int = 4;

pub const MPV_LOG_LEVEL_FATAL: c_int = 10;
pub const MPV_LOG_LEVEL_ERROR: c_int = 20;
pub const MPV_LOG_LEVEL_WARN: c_int = 30;
pub const MPV_LOG_LEVEL_INFO: c_int = 40;

pub const MPV_ERROR_INVALID_PARAMETER: c_int = -4;
/// `MPV_ERROR_LOADING_FAILED`.
pub const MPV_ERROR_LOADING_FAILED: c_int = -13;
pub const MPV_ERROR_UNINITIALIZED: c_int = -3;

/// Opaque `mpv_handle`.
#[repr(C)]
pub struct RawMpvHandle {
    _private: [u8; 0],
}

#[repr(C)]
struct RawMpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct RawLogMessage {
    prefix: *const c_char,
    level: *const c_char,
    text: *const c_char,
    log_level: c_int,
}

#[repr(C)]
struct RawEndFile {
    reason: c_int,
    error: c_int,
}

#[repr(C)]
struct RawEventProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

type CreateFn = unsafe extern "C" fn() -> *mut RawMpvHandle;
type InitializeFn = unsafe extern "C" fn(*mut RawMpvHandle) -> c_int;
type TerminateDestroyFn = unsafe extern "C" fn(*mut RawMpvHandle);
type SetOptionFn = unsafe extern "C" fn(*mut RawMpvHandle, *const c_char, c_int, *mut c_void) -> c_int;
type SetOptionStringFn = unsafe extern "C" fn(*mut RawMpvHandle, *const c_char, *const c_char) -> c_int;
type CommandFn = unsafe extern "C" fn(*mut RawMpvHandle, *mut *const c_char) -> c_int;
type CommandAsyncFn = unsafe extern "C" fn(*mut RawMpvHandle, u64, *mut *const c_char) -> c_int;
type SetPropertyFn = unsafe extern "C" fn(*mut RawMpvHandle, *const c_char, c_int, *mut c_void) -> c_int;
type SetPropertyStringFn = unsafe extern "C" fn(*mut RawMpvHandle, *const c_char, *const c_char) -> c_int;
type GetPropertyFn = unsafe extern "C" fn(*mut RawMpvHandle, *const c_char, c_int, *mut c_void) -> c_int;
type GetPropertyStringFn = unsafe extern "C" fn(*mut RawMpvHandle, *const c_char) -> *mut c_char;
type ObservePropertyFn = unsafe extern "C" fn(*mut RawMpvHandle, u64, *const c_char, c_int) -> c_int;
type WaitEventFn = unsafe extern "C" fn(*mut RawMpvHandle, c_double) -> *mut RawMpvEvent;
type WakeupFn = unsafe extern "C" fn(*mut RawMpvHandle);
type FreeFn = unsafe extern "C" fn(*mut c_void);
type ErrorStringFn = unsafe extern "C" fn(c_int) -> *const c_char;
type RequestLogMessagesFn = unsafe extern "C" fn(*mut RawMpvHandle, *const c_char) -> c_int;
type ClientApiVersionFn = unsafe extern "C" fn() -> c_ulong;

/// `mpv_render_param_type` values used by the macOS OpenGL render path.
pub const MPV_RENDER_PARAM_INVALID: c_int = 0;
pub const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
pub const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
pub const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
pub const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;
pub const MPV_RENDER_PARAM_DEPTH: c_int = 5;
/// `render.h`: the X11 `Display*` (data is the pointer itself), "sometimes used for hwdec";
/// it must stay valid for the lifetime of the render context.
pub const MPV_RENDER_PARAM_X11_DISPLAY: c_int = 8;
/// `render.h`: the `struct wl_display*` (data is the pointer itself), same rules as X11.
pub const MPV_RENDER_PARAM_WL_DISPLAY: c_int = 9;
pub const MPV_RENDER_PARAM_DRM_DISPLAY_V2: c_int = 16;

/// The windowing system of the GDK display a Linux GL render context draws on (RLX-03).
/// libmpv needs that display for direct hardware-decoding interop (VA-API, VDPAU); without it
/// `hwdec=auto` falls back to a copy-back decoder or to software decoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderDisplay {
    X11,
    Wayland,
    /// No windowing system: the pointer is a [`DrmParams`].
    Drm,
}

/// `mpv_opengl_drm_params_v2`, with only the render node for hardware decoding.
#[repr(C)]
#[derive(Debug)]
pub struct DrmParams {
    fd: c_int,
    crtc_id: c_int,
    connector_id: c_int,
    atomic_request: *mut *mut c_void,
    render_fd: c_int,
}

impl DrmParams {
    pub const fn render_node(render_fd: c_int) -> Self {
        Self {
            fd: -1,
            crtc_id: 0,
            connector_id: 0,
            atomic_request: ptr::null_mut(),
            render_fd,
        }
    }
}

impl RenderDisplay {
    /// From the GType name of the `GdkDisplay` (`GdkX11Display`, `GdkWaylandDisplay`). Other GDK
    /// backends (Broadway) have no native display for libmpv.
    pub fn from_gdk_display_type(name: &str) -> Option<Self> {
        match name {
            "GdkX11Display" => Some(Self::X11),
            "GdkWaylandDisplay" => Some(Self::Wayland),
            _ => None,
        }
    }

    /// The `mpv_render_param_type` that carries this display to `mpv_render_context_create`.
    pub const fn render_param(self) -> c_int {
        match self {
            Self::X11 => MPV_RENDER_PARAM_X11_DISPLAY,
            Self::Wayland => MPV_RENDER_PARAM_WL_DISPLAY,
            Self::Drm => MPV_RENDER_PARAM_DRM_DISPLAY_V2,
        }
    }
}

#[repr(C)]
pub struct MpvRenderParam {
    pub kind: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvOpenGlInitParams {
    pub get_proc_address: Option<unsafe extern "C" fn(ctx: *mut c_void, name: *const c_char) -> *mut c_void>,
    pub get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
pub struct MpvOpenGlFbo {
    pub fbo: c_int,
    pub w: c_int,
    pub h: c_int,
    pub internal_format: c_int,
}

pub type MpvRenderUpdateFn = unsafe extern "C" fn(callback_ctx: *mut c_void);
type RenderContextCreateFn =
    unsafe extern "C" fn(res: *mut *mut c_void, mpv: *mut RawMpvHandle, params: *mut MpvRenderParam) -> c_int;
type RenderContextRenderFn = unsafe extern "C" fn(ctx: *mut c_void, params: *mut MpvRenderParam) -> c_int;
type RenderContextSetUpdateCallbackFn =
    unsafe extern "C" fn(ctx: *mut c_void, callback: Option<MpvRenderUpdateFn>, callback_ctx: *mut c_void);
type RenderContextReportSwapFn = unsafe extern "C" fn(ctx: *mut c_void);
type RenderContextFreeFn = unsafe extern "C" fn(ctx: *mut c_void);

/// The loaded libmpv function table.
pub struct MpvApi {
    path: PathBuf,
    create: CreateFn,
    initialize: InitializeFn,
    terminate_destroy: TerminateDestroyFn,
    set_option: SetOptionFn,
    set_option_string: SetOptionStringFn,
    command: CommandFn,
    command_async: CommandAsyncFn,
    set_property: SetPropertyFn,
    set_property_string: SetPropertyStringFn,
    get_property: GetPropertyFn,
    get_property_string: GetPropertyStringFn,
    observe_property: ObservePropertyFn,
    wait_event: WaitEventFn,
    wakeup: WakeupFn,
    free: FreeFn,
    error_string: ErrorStringFn,
    request_log_messages: RequestLogMessagesFn,
    client_api_version: ClientApiVersionFn,
    render_context_create: Option<RenderContextCreateFn>,
    render_context_render: Option<RenderContextRenderFn>,
    render_context_set_update_callback: Option<RenderContextSetUpdateCallbackFn>,
    render_context_report_swap: Option<RenderContextReportSwapFn>,
    render_context_free: Option<RenderContextFreeFn>,
    // Keeps the function pointers above valid; never unloaded.
    _library: Library,
}

impl std::fmt::Debug for MpvApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MpvApi")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

static GLOBAL_API: OnceLock<MpvApi> = OnceLock::new();
static LOAD_LOCK: Mutex<()> = Mutex::new(());

/// Platform file names for libmpv, most specific first.
pub fn library_file_names() -> &'static [&'static str] {
    if cfg!(windows) {
        &["libmpv-2.dll", "mpv-2.dll"]
    } else if cfg!(target_os = "macos") {
        &["libmpv.2.dylib", "libmpv.dylib"]
    } else {
        &["libmpv.so.2", "libmpv.so"]
    }
}

/// Builds the ordered list of libmpv locations to try (mirrors `MpvApi::load` in
/// `player_bridge.cpp`): the explicit override, then each search directory, then the bare
/// file name (system loader search path), then well-known system locations.
pub fn library_candidates(env_override: Option<&Path>, search_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = env_override.filter(|path| !path.as_os_str().is_empty()) {
        candidates.push(path.to_path_buf());
    }
    for dir in search_dirs {
        for name in library_file_names() {
            candidates.push(dir.join(name));
        }
    }
    for name in library_file_names() {
        candidates.push(PathBuf::from(name));
    }
    if cfg!(windows) {
        candidates.push(PathBuf::from(r"C:\msys64\ucrt64\bin\libmpv-2.dll"));
    } else if cfg!(target_os = "macos") {
        candidates.push(PathBuf::from("/opt/homebrew/lib/libmpv.2.dylib"));
        candidates.push(PathBuf::from("/usr/local/lib/libmpv.2.dylib"));
    }
    let mut seen = std::collections::HashSet::new();
    candidates.retain(|path| seen.insert(path.clone()));
    candidates
}

/// Returns the first candidate that exists on disk (bare names are skipped).
pub fn find_library(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates
        .iter()
        .find(|path| path.components().count() > 1 && path.is_file())
        .cloned()
}

/// The process-wide libmpv API, if it has been loaded.
pub fn global_api() -> Option<&'static MpvApi> {
    GLOBAL_API.get()
}

/// Loads libmpv once per process from the first loadable candidate.
/// A failed attempt is not cached, so a later call can succeed after staging the library.
pub fn load_global(candidates: &[PathBuf]) -> Result<&'static MpvApi, PlayerError> {
    if let Some(api) = GLOBAL_API.get() {
        return Ok(api);
    }
    let _guard = LOAD_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(api) = GLOBAL_API.get() {
        return Ok(api);
    }
    let mut failures = Vec::new();
    for candidate in candidates {
        match MpvApi::load(candidate) {
            Ok(api) => {
                log::info!("loaded libmpv from {}", api.path.display());
                return Ok(GLOBAL_API.get_or_init(|| api));
            }
            Err(error @ PlayerError::MissingSymbol(_)) => return Err(error),
            Err(error) => failures.push(format!("{}: {error}", candidate.display())),
        }
    }
    Err(PlayerError::LibraryLoad(format!(
        "no usable libmpv found; set {LIBMPV_PATH_ENV} or stage it next to the app ({})",
        failures.join("; ")
    )))
}

fn open_library(path: &Path) -> Result<Library, libloading::Error> {
    #[cfg(windows)]
    {
        use libloading::os::windows::{LOAD_WITH_ALTERED_SEARCH_PATH, Library as WinLibrary};
        let flags = if path.components().count() > 1 {
            LOAD_WITH_ALTERED_SEARCH_PATH
        } else {
            0
        };
        // SAFETY: loading libmpv runs its initialisers, which have no preconditions.
        unsafe { WinLibrary::load_with_flags(path, flags) }.map(Library::from)
    }
    #[cfg(not(windows))]
    {
        // SAFETY: loading libmpv runs its initialisers, which have no preconditions.
        unsafe { Library::new(path) }
    }
}

macro_rules! symbol {
    ($library:expr, $name:literal) => {{
        // SAFETY: the symbol type matches the libmpv client.h or render.h prototype.
        let symbol = unsafe { $library.get(concat!($name, "\0").as_bytes()) }
            .map_err(|_| PlayerError::MissingSymbol($name.to_string()))?;
        *symbol
    }};
}

macro_rules! optional_symbol {
    ($library:expr, $name:literal) => {{
        // SAFETY: optional export; type matches the libmpv client.h/render.h prototype.
        unsafe { $library.get(concat!($name, "\0").as_bytes()) }
            .ok()
            .map(|symbol| *symbol)
    }};
}

impl MpvApi {
    /// Loads libmpv from `path` and resolves every required export.
    pub fn load(path: &Path) -> Result<Self, PlayerError> {
        let library = open_library(path).map_err(|error| PlayerError::LibraryLoad(error.to_string()))?;
        Ok(Self {
            path: path.to_path_buf(),
            create: symbol!(library, "mpv_create"),
            initialize: symbol!(library, "mpv_initialize"),
            terminate_destroy: symbol!(library, "mpv_terminate_destroy"),
            set_option: symbol!(library, "mpv_set_option"),
            set_option_string: symbol!(library, "mpv_set_option_string"),
            command: symbol!(library, "mpv_command"),
            command_async: symbol!(library, "mpv_command_async"),
            set_property: symbol!(library, "mpv_set_property"),
            set_property_string: symbol!(library, "mpv_set_property_string"),
            get_property: symbol!(library, "mpv_get_property"),
            get_property_string: symbol!(library, "mpv_get_property_string"),
            observe_property: symbol!(library, "mpv_observe_property"),
            wait_event: symbol!(library, "mpv_wait_event"),
            wakeup: symbol!(library, "mpv_wakeup"),
            free: symbol!(library, "mpv_free"),
            error_string: symbol!(library, "mpv_error_string"),
            request_log_messages: symbol!(library, "mpv_request_log_messages"),
            client_api_version: symbol!(library, "mpv_client_api_version"),
            render_context_create: optional_symbol!(&library, "mpv_render_context_create"),
            render_context_render: optional_symbol!(&library, "mpv_render_context_render"),
            render_context_set_update_callback: optional_symbol!(
                &library,
                "mpv_render_context_set_update_callback"
            ),
            render_context_report_swap: optional_symbol!(&library, "mpv_render_context_report_swap"),
            render_context_free: optional_symbol!(&library, "mpv_render_context_free"),
            _library: library,
        })
    }

    /// Path the library was loaded from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// `mpv_client_api_version()` as `(major, minor)`.
    pub fn client_api_version(&self) -> (u32, u32) {
        // SAFETY: no arguments, returns a plain integer.
        let version = unsafe { (self.client_api_version)() };
        {
            // C unsigned long is 32 bits on Windows and 64 on Linux x86_64.
            #[allow(clippy::unnecessary_cast)]
            let version = version as u32;
            (version >> 16, version & 0xFFFF)
        }
    }

    /// Whether the loaded libmpv exports the render API (macOS OpenGL path).
    pub fn has_render_api(&self) -> bool {
        self.render_context_create.is_some()
            && self.render_context_render.is_some()
            && self.render_context_set_update_callback.is_some()
            && self.render_context_report_swap.is_some()
            && self.render_context_free.is_some()
    }

    /// `mpv_error_string(code)`.
    pub fn error_text(&self, code: c_int) -> String {
        // SAFETY: mpv_error_string returns a static string (or null) for any code.
        let text = unsafe { (self.error_string)(code) };
        if text.is_null() {
            "unknown".into()
        } else {
            // SAFETY: non-null static NUL-terminated string owned by libmpv.
            unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
        }
    }

    fn error(&self, operation: &str, code: c_int) -> PlayerError {
        PlayerError::Mpv {
            operation: operation.to_string(),
            code,
            message: self.error_text(code),
        }
    }
}

/// An owned event copied out of libmpv's event buffer.
#[derive(Debug, Clone, PartialEq)]
pub enum MpvEvent {
    None,
    Shutdown,
    LogMessage {
        prefix: String,
        level: String,
        text: String,
        log_level: i32,
    },
    StartFile,
    EndFile {
        reason: i32,
        error: i32,
    },
    FileLoaded,
    VideoReconfig,
    AudioReconfig,
    Seek,
    PlaybackRestart,
    PropertyChange {
        name: String,
        reply_userdata: u64,
        string_value: Option<String>,
        double_value: Option<f64>,
        flag_value: Option<bool>,
    },
    CommandReply {
        reply_userdata: u64,
        error: i32,
    },
    Other(i32),
}

/// Call once at startup, before spawning workers. Keep the C number format required by libmpv.
#[cfg(target_os = "linux")]
pub fn init_linux_locale() {
    const LC_ALL: c_int = 6;
    unsafe extern "C" {
        fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char;
    }
    // SAFETY: single-threaded startup, valid LC_ALL and an empty locale string to
    // select the environment's locale, matching GTK's normal initialization.
    unsafe { setlocale(LC_ALL, c"".as_ptr()) };
    let _ = ensure_c_numeric_locale();
}

/// Sets `LC_NUMERIC` to `"C"`: libmpv refuses to create a handle under locales that use
/// comma decimals (same requirement as `player_bridge.cpp`).
pub fn ensure_c_numeric_locale() -> bool {
    #[cfg(target_os = "linux")]
    {
        static INITIALIZED: OnceLock<bool> = OnceLock::new();
        *INITIALIZED.get_or_init(set_c_numeric_locale)
    }
    #[cfg(not(target_os = "linux"))]
    set_c_numeric_locale()
}

fn set_c_numeric_locale() -> bool {
    #[cfg(any(windows, target_os = "macos"))]
    const LC_NUMERIC: c_int = 4;
    #[cfg(all(unix, not(target_os = "macos")))]
    const LC_NUMERIC: c_int = 1;
    unsafe extern "C" {
        fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char;
    }
    // SAFETY: valid category constant and static NUL-terminated locale name.
    !unsafe { setlocale(LC_NUMERIC, c"C".as_ptr()) }.is_null()
}

/// An owned libmpv client handle. `mpv_terminate_destroy` runs on drop.
///
/// The libmpv client API is thread-safe, so the handle is `Send + Sync`; only
/// [`MpvHandle::wait_event`] must not be called from more than one thread at a time.
pub struct MpvHandle {
    api: &'static MpvApi,
    raw: *mut RawMpvHandle,
}

// SAFETY: libmpv's client API is documented as thread-safe for all functions used here.
unsafe impl Send for MpvHandle {}
// SAFETY: see above; shared access only issues thread-safe client calls.
unsafe impl Sync for MpvHandle {}

impl std::fmt::Debug for MpvHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MpvHandle").field("raw", &self.raw).finish()
    }
}

fn c_string(value: &str) -> Result<CString, c_int> {
    CString::new(value).map_err(|_| MPV_ERROR_INVALID_PARAMETER)
}

fn status(code: c_int) -> Result<(), c_int> {
    if code < 0 { Err(code) } else { Ok(()) }
}

impl MpvHandle {
    /// `mpv_create()` (after forcing the C numeric locale).
    pub fn create(api: &'static MpvApi) -> Result<Self, PlayerError> {
        if !ensure_c_numeric_locale() {
            return Err(PlayerError::Platform(
                "setlocale(LC_NUMERIC, \"C\") failed".into(),
            ));
        }
        // SAFETY: no preconditions.
        let raw = unsafe { (api.create)() };
        if raw.is_null() {
            return Err(PlayerError::Mpv {
                operation: "mpv_create".into(),
                code: MPV_ERROR_UNINITIALIZED,
                message: "mpv_create returned null".into(),
            });
        }
        Ok(Self { api, raw })
    }

    pub fn api(&self) -> &'static MpvApi {
        self.api
    }

    /// Maps a negative libmpv status into a [`PlayerError`].
    pub fn check(&self, operation: &str, result: Result<(), c_int>) -> Result<(), PlayerError> {
        result.map_err(|code| self.api.error(operation, code))
    }

    pub fn initialize(&self) -> Result<(), PlayerError> {
        // SAFETY: valid handle.
        let code = unsafe { (self.api.initialize)(self.raw) };
        self.check("mpv_initialize", status(code))
    }

    pub fn request_log_messages(&self, min_level: &str) -> Result<(), c_int> {
        let level = c_string(min_level)?;
        // SAFETY: valid handle and NUL-terminated string.
        status(unsafe { (self.api.request_log_messages)(self.raw, level.as_ptr()) })
    }

    pub fn set_option_string(&self, name: &str, value: &str) -> Result<(), c_int> {
        let name = c_string(name)?;
        let value = c_string(value)?;
        // SAFETY: valid handle and NUL-terminated strings.
        status(unsafe { (self.api.set_option_string)(self.raw, name.as_ptr(), value.as_ptr()) })
    }

    pub fn set_option_i64(&self, name: &str, value: i64) -> Result<(), c_int> {
        let name = c_string(name)?;
        let mut value = value;
        // SAFETY: valid handle; data points to an i64 matching MPV_FORMAT_INT64.
        status(unsafe {
            (self.api.set_option)(
                self.raw,
                name.as_ptr(),
                MPV_FORMAT_INT64,
                (&mut value as *mut i64).cast(),
            )
        })
    }

    fn with_args<T>(args: &[&str], call: impl FnOnce(*mut *const c_char) -> T) -> Result<T, c_int> {
        let owned = args
            .iter()
            .map(|arg| c_string(arg))
            .collect::<Result<Vec<_>, _>>()?;
        let mut pointers: Vec<*const c_char> = owned.iter().map(|arg| arg.as_ptr()).collect();
        pointers.push(ptr::null());
        Ok(call(pointers.as_mut_ptr()))
    }

    /// `mpv_command` (synchronous).
    pub fn command(&self, args: &[&str]) -> Result<(), c_int> {
        if args.is_empty() {
            return Err(MPV_ERROR_INVALID_PARAMETER);
        }
        // SAFETY: valid handle and NULL-terminated argument array of C strings.
        let code = Self::with_args(args, |argv| unsafe { (self.api.command)(self.raw, argv) })?;
        status(code)
    }

    /// `mpv_command_async`; completion arrives as [`MpvEvent::CommandReply`].
    pub fn command_async(&self, reply_userdata: u64, args: &[&str]) -> Result<(), c_int> {
        if args.is_empty() {
            return Err(MPV_ERROR_INVALID_PARAMETER);
        }
        // SAFETY: valid handle and NULL-terminated argument array (copied by libmpv).
        let code = Self::with_args(args, |argv| unsafe {
            (self.api.command_async)(self.raw, reply_userdata, argv)
        })?;
        status(code)
    }

    pub fn set_property_string(&self, name: &str, value: &str) -> Result<(), c_int> {
        let name = c_string(name)?;
        let value = c_string(value)?;
        // SAFETY: valid handle and NUL-terminated strings.
        status(unsafe { (self.api.set_property_string)(self.raw, name.as_ptr(), value.as_ptr()) })
    }

    fn set_property_raw(&self, name: &str, format: c_int, data: *mut c_void) -> Result<(), c_int> {
        let name = c_string(name)?;
        // SAFETY: valid handle; callers pass data matching `format`.
        status(unsafe { (self.api.set_property)(self.raw, name.as_ptr(), format, data) })
    }

    pub fn set_property_flag(&self, name: &str, value: bool) -> Result<(), c_int> {
        let mut flag: c_int = c_int::from(value);
        self.set_property_raw(name, MPV_FORMAT_FLAG, (&mut flag as *mut c_int).cast())
    }

    pub fn set_property_i64(&self, name: &str, value: i64) -> Result<(), c_int> {
        let mut value = value;
        self.set_property_raw(name, MPV_FORMAT_INT64, (&mut value as *mut i64).cast())
    }

    pub fn set_property_f64(&self, name: &str, value: f64) -> Result<(), c_int> {
        let mut value = value;
        self.set_property_raw(name, MPV_FORMAT_DOUBLE, (&mut value as *mut f64).cast())
    }

    fn get_property_raw(&self, name: &str, format: c_int, data: *mut c_void) -> Result<(), c_int> {
        let name = c_string(name)?;
        // SAFETY: valid handle; callers pass storage matching `format`.
        status(unsafe { (self.api.get_property)(self.raw, name.as_ptr(), format, data) })
    }

    pub fn get_f64(&self, name: &str) -> Option<f64> {
        let mut value = 0.0f64;
        self.get_property_raw(name, MPV_FORMAT_DOUBLE, (&mut value as *mut f64).cast())
            .ok()
            .map(|_| value)
    }

    pub fn get_i64(&self, name: &str) -> Option<i64> {
        let mut value = 0i64;
        self.get_property_raw(name, MPV_FORMAT_INT64, (&mut value as *mut i64).cast())
            .ok()
            .map(|_| value)
    }

    pub fn get_flag(&self, name: &str) -> Option<bool> {
        let mut value: c_int = 0;
        self.get_property_raw(name, MPV_FORMAT_FLAG, (&mut value as *mut c_int).cast())
            .ok()
            .map(|_| value != 0)
    }

    /// Reads a property with `MPV_FORMAT_STRING` (freed with `mpv_free`).
    pub fn get_string(&self, name: &str) -> Option<String> {
        let mut value: *mut c_char = ptr::null_mut();
        self.get_property_raw(name, MPV_FORMAT_STRING, (&mut value as *mut *mut c_char).cast())
            .ok()?;
        self.take_string(value)
    }

    /// `mpv_get_property_string`.
    pub fn get_property_string(&self, name: &str) -> Option<String> {
        let name = c_string(name).ok()?;
        // SAFETY: valid handle and NUL-terminated name; result is freed by `take_string`.
        let value = unsafe { (self.api.get_property_string)(self.raw, name.as_ptr()) };
        self.take_string(value)
    }

    fn take_string(&self, value: *mut c_char) -> Option<String> {
        if value.is_null() {
            return None;
        }
        // SAFETY: non-null NUL-terminated string allocated by libmpv, freed exactly once.
        let text = unsafe { CStr::from_ptr(value) }.to_string_lossy().into_owned();
        // SAFETY: `value` was allocated by libmpv and is not used afterwards.
        unsafe { (self.api.free)(value.cast()) };
        Some(text)
    }

    /// `mpv_observe_property`; changes arrive as [`MpvEvent::PropertyChange`].
    pub fn observe_property(&self, reply_userdata: u64, name: &str, format: c_int) -> Result<(), c_int> {
        let name = c_string(name)?;
        // SAFETY: valid handle and NUL-terminated name.
        status(unsafe { (self.api.observe_property)(self.raw, reply_userdata, name.as_ptr(), format) })
    }

    /// `mpv_wakeup`: makes a blocked [`MpvHandle::wait_event`] return.
    pub fn wakeup(&self) {
        // SAFETY: valid handle.
        unsafe { (self.api.wakeup)(self.raw) };
    }

    /// `mpv_wait_event`, copying the event data out of libmpv's buffer.
    pub fn wait_event(&self, timeout_seconds: f64) -> MpvEvent {
        // SAFETY: valid handle; the returned event is valid until the next wait_event call
        // on this handle, and is fully copied below before returning.
        let event = unsafe { (self.api.wait_event)(self.raw, timeout_seconds) };
        if event.is_null() {
            return MpvEvent::None;
        }
        // SAFETY: non-null pointer to libmpv's event buffer.
        let event = unsafe { &*event };
        match event.event_id {
            MPV_EVENT_NONE => MpvEvent::None,
            MPV_EVENT_SHUTDOWN => MpvEvent::Shutdown,
            MPV_EVENT_LOG_MESSAGE if !event.data.is_null() => {
                // SAFETY: data points to mpv_event_log_message for this event id.
                let message = unsafe { &*(event.data as *const RawLogMessage) };
                MpvEvent::LogMessage {
                    prefix: cstr_or_empty(message.prefix),
                    level: cstr_or_empty(message.level),
                    text: cstr_or_empty(message.text),
                    log_level: message.log_level,
                }
            }
            MPV_EVENT_START_FILE => MpvEvent::StartFile,
            MPV_EVENT_END_FILE if !event.data.is_null() => {
                // SAFETY: data points to mpv_event_end_file for this event id.
                let end = unsafe { &*(event.data as *const RawEndFile) };
                MpvEvent::EndFile {
                    reason: end.reason,
                    error: end.error,
                }
            }
            MPV_EVENT_FILE_LOADED => MpvEvent::FileLoaded,
            MPV_EVENT_VIDEO_RECONFIG => MpvEvent::VideoReconfig,
            MPV_EVENT_AUDIO_RECONFIG => MpvEvent::AudioReconfig,
            MPV_EVENT_SEEK => MpvEvent::Seek,
            MPV_EVENT_PLAYBACK_RESTART => MpvEvent::PlaybackRestart,
            MPV_EVENT_PROPERTY_CHANGE if !event.data.is_null() => {
                // SAFETY: data points to mpv_event_property for this event id.
                let property = unsafe { &*(event.data as *const RawEventProperty) };
                let mut string_value = None;
                let mut double_value = None;
                let mut flag_value = None;
                if !property.data.is_null() {
                    match property.format {
                        MPV_FORMAT_STRING => {
                            // SAFETY: string property data is a char* valid during this event.
                            let value = unsafe { *(property.data as *const *const c_char) };
                            if !value.is_null() {
                                string_value =
                                    Some(unsafe { CStr::from_ptr(value) }.to_string_lossy().into_owned());
                            }
                        }
                        MPV_FORMAT_DOUBLE => {
                            // SAFETY: double property data is a double valid during this event.
                            double_value = Some(unsafe { *(property.data as *const f64) });
                        }
                        MPV_FORMAT_FLAG => {
                            // SAFETY: flag property data is a c_int valid during this event.
                            flag_value = Some(unsafe { *(property.data as *const c_int) } != 0);
                        }
                        _ => {}
                    }
                }
                MpvEvent::PropertyChange {
                    name: cstr_or_empty(property.name),
                    reply_userdata: event.reply_userdata,
                    string_value,
                    double_value,
                    flag_value,
                }
            }
            MPV_EVENT_COMMAND_REPLY => MpvEvent::CommandReply {
                reply_userdata: event.reply_userdata,
                error: event.error,
            },
            other => MpvEvent::Other(other),
        }
    }
}

impl Drop for MpvHandle {
    fn drop(&mut self) {
        // SAFETY: valid handle, destroyed exactly once.
        unsafe { (self.api.terminate_destroy)(self.raw) };
    }
}

/// Owned mpv render context (OpenGL API for the macOS CAOpenGLLayer host).
pub struct MpvRenderContext {
    api: &'static MpvApi,
    raw: *mut c_void,
}

// SAFETY: libmpv render API calls must be serialized by the caller (the layer render
// queue/locks in the macOS host); the context itself has no thread affinity beyond the
// OpenGL context being current on the calling thread.
unsafe impl Send for MpvRenderContext {}

impl std::fmt::Debug for MpvRenderContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MpvRenderContext")
            .field("raw", &self.raw)
            .finish()
    }
}

impl MpvRenderContext {
    /// Creates an OpenGL render context. The caller must have a current OpenGL context
    /// matching the proc-address loader.
    pub fn create_opengl(
        handle: &MpvHandle,
        get_proc_address: unsafe extern "C" fn(ctx: *mut c_void, name: *const c_char) -> *mut c_void,
        get_proc_address_ctx: *mut c_void,
    ) -> Result<Self, PlayerError> {
        let api = handle.api();
        let create = api
            .render_context_create
            .ok_or_else(|| PlayerError::MissingSymbol("mpv_render_context_create".into()))?;
        let mut init = MpvOpenGlInitParams {
            get_proc_address: Some(get_proc_address),
            get_proc_address_ctx,
        };
        let mut params = [
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_API_TYPE,
                data: c"opengl".as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                data: (&mut init as *mut MpvOpenGlInitParams).cast(),
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];
        let mut raw: *mut c_void = ptr::null_mut();
        // SAFETY: valid handle, initialized params terminated by INVALID.
        let code = unsafe { create(&mut raw, handle.raw, params.as_mut_ptr()) };
        if code < 0 {
            return Err(api.error("mpv_render_context_create", code));
        }
        if raw.is_null() {
            return Err(PlayerError::Platform(
                "mpv_render_context_create returned null".into(),
            ));
        }
        Ok(Self { api, raw })
    }

    /// Renders a frame into the current OpenGL FBO (upstream player_bridge.mm drawInCGLContext).
    pub fn render(&self, fbo: c_int, width: c_int, height: c_int, depth: c_int) -> Result<(), c_int> {
        let render = self.api.render_context_render.ok_or(MPV_ERROR_UNINITIALIZED)?;
        let mut fbo = MpvOpenGlFbo {
            fbo,
            w: width,
            h: height,
            internal_format: 0,
        };
        let mut flip_y: c_int = 1;
        let mut depth = depth;
        // The layer on macOS may draw on the main thread, which must not wait for a picture's time.
        let mut block = c_int::from(!cfg!(target_os = "macos"));
        let mut params = [
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_OPENGL_FBO,
                data: (&mut fbo as *mut MpvOpenGlFbo).cast(),
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_FLIP_Y,
                data: (&mut flip_y as *mut c_int).cast(),
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_DEPTH,
                data: (&mut depth as *mut c_int).cast(),
            },
            MpvRenderParam {
                kind: 12, // MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME
                data: (&mut block as *mut c_int).cast(),
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];
        // SAFETY: valid render context and terminated params.
        status(unsafe { render(self.raw, params.as_mut_ptr()) })
    }

    /// Acknowledges a frame without drawing it, for a host that is not on screen.
    pub fn skip(&self) -> Result<(), c_int> {
        let render = self.api.render_context_render.ok_or(MPV_ERROR_UNINITIALIZED)?;
        let mut fbo = MpvOpenGlFbo {
            fbo: 0,
            w: 1,
            h: 1,
            internal_format: 0,
        };
        let (mut skip, mut block): (c_int, c_int) = (1, 0);
        let mut params = [
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_OPENGL_FBO,
                data: (&mut fbo as *mut MpvOpenGlFbo).cast(),
            },
            MpvRenderParam {
                kind: 12, // MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME
                data: (&mut block as *mut c_int).cast(),
            },
            MpvRenderParam {
                kind: 13, // MPV_RENDER_PARAM_SKIP_RENDERING
                data: (&mut skip as *mut c_int).cast(),
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];
        // SAFETY: valid render context and terminated params.
        status(unsafe { render(self.raw, params.as_mut_ptr()) })
    }

    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    pub fn set_update_callback(&self, callback: Option<MpvRenderUpdateFn>, ctx: *mut c_void) {
        if let Some(set) = self.api.render_context_set_update_callback {
            // SAFETY: valid context pointer; callback/ctx owned by the caller.
            unsafe { set(self.raw, callback, ctx) };
        }
    }

    pub fn report_swap(&self) {
        if let Some(report) = self.api.render_context_report_swap {
            // SAFETY: valid render context.
            unsafe { report(self.raw) };
        }
    }
}

impl Drop for MpvRenderContext {
    fn drop(&mut self) {
        if let Some(free) = self.api.render_context_free {
            // SAFETY: `self.raw` was created by this api and is freed once.
            unsafe { free(self.raw) };
        }
        self.raw = ptr::null_mut();
    }
}

/// Resolve render.h symbols from the exact library that owns the client handle.
pub(crate) mod render {
    use std::ptr::NonNull;
    use std::sync::Arc;

    use tokio::sync::mpsc::Sender;

    use super::*;

    #[repr(C)]
    struct Param {
        kind: c_int,
        data: *mut c_void,
    }

    impl Param {
        const END: Self = Self {
            kind: 0,
            data: ptr::null_mut(),
        };

        fn value<T>(kind: c_int, data: &mut T) -> Self {
            Self {
                kind,
                data: ptr::from_mut(data).cast(),
            }
        }

        fn text(kind: c_int, text: &'static CStr) -> Self {
            Self {
                kind,
                data: text.as_ptr().cast_mut().cast(),
            }
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) type GetProc = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;

    #[cfg(target_os = "linux")]
    #[repr(C)]
    struct GlInit {
        get_proc_address: GetProc,
        get_proc_address_ctx: *mut c_void,
    }

    #[cfg(target_os = "linux")]
    #[repr(C)]
    struct GlFbo {
        fbo: c_int,
        width: c_int,
        height: c_int,
        internal_format: c_int,
    }

    type Raw = *mut c_void;
    type Create = unsafe extern "C" fn(*mut Raw, *mut RawMpvHandle, *mut Param) -> c_int;
    type SetUpdate = unsafe extern "C" fn(Raw, Option<unsafe extern "C" fn(Raw)>, Raw);
    type Render = unsafe extern "C" fn(Raw, *mut Param) -> c_int;
    type Free = unsafe extern "C" fn(Raw);

    /// Non-Send: all rendering (including destruction) happens on the creating thread.
    /// The client stays alive until after mpv_render_context_free, even on a host timeout.
    pub(crate) struct Context {
        handle: Arc<MpvHandle>,
        raw: NonNull<c_void>,
        set_update: SetUpdate,
        render: Render,
        free: Free,
        _wake: Arc<Sender<()>>,
    }

    unsafe extern "C" fn update(data: Raw) {
        // SAFETY: the sender stays pinned until after unregister + context_free.
        // mpv can call here from any thread, including synchronously during registration.
        let sender = unsafe { &*data.cast::<Sender<()>>() };
        // A capacity-one queue coalesces notifications. Never call GTK or mpv here.
        let _ = sender.try_send(());
    }

    impl Context {
        pub(crate) fn software(handle: Arc<MpvHandle>, wake: Sender<()>) -> Result<Self, PlayerError> {
            Self::new(handle, wake, &mut [Param::text(1, c"sw"), Param::END])
        }

        /// The caller keeps this GL context current for creation, rendering and destruction.
        /// `display` is the native X11 `Display*` or Wayland `wl_display*` of the GDK display the
        /// GL context belongs to (RLX-03); the caller keeps it alive until this context is dropped
        /// (`render.h`: valid for the lifetime of the render context).
        #[cfg(target_os = "linux")]
        pub(crate) fn opengl(
            handle: Arc<MpvHandle>,
            wake: Sender<()>,
            get_proc_address: GetProc,
            display: Option<(RenderDisplay, NonNull<c_void>)>,
        ) -> Result<Self, PlayerError> {
            let mut gl = GlInit {
                get_proc_address,
                get_proc_address_ctx: ptr::null_mut(),
            };
            let native = match display {
                // `render.h` / `libmpv_gl.c`: the param data is the display pointer itself.
                Some((kind, pointer)) => Param {
                    kind: kind.render_param(),
                    data: pointer.as_ptr(),
                },
                None => Param::END,
            };
            Self::new(
                handle,
                wake,
                &mut [
                    Param::text(MPV_RENDER_PARAM_API_TYPE, c"opengl"),
                    Param::value(MPV_RENDER_PARAM_OPENGL_INIT_PARAMS, &mut gl),
                    native,
                    Param::END,
                ],
            )
        }

        fn new(handle: Arc<MpvHandle>, wake: Sender<()>, params: &mut [Param]) -> Result<Self, PlayerError> {
            let library = &handle.api._library;
            let create: Create = symbol!(library, "mpv_render_context_create");
            let set_update: SetUpdate = symbol!(library, "mpv_render_context_set_update_callback");
            let render: Render = symbol!(library, "mpv_render_context_render");
            let free: Free = symbol!(library, "mpv_render_context_free");
            let mut raw = ptr::null_mut();
            // SAFETY: the client is initialized, params is terminated and points into its
            // caller's stack.
            let code = unsafe { create(&mut raw, handle.raw, params.as_mut_ptr()) };
            if code < 0 {
                return Err(handle.api.error("mpv_render_context_create", code));
            }
            let raw = NonNull::new(raw).ok_or_else(|| PlayerError::Platform("null mpv renderer".into()))?;
            let wake = Arc::new(wake);
            // SAFETY: stable Arc allocation retained for the whole callback lifetime.
            unsafe { set_update(raw.as_ptr(), Some(update), Arc::as_ptr(&wake).cast_mut().cast()) };
            Ok(Self {
                handle,
                raw,
                set_update,
                render,
                free,
                _wake: wake,
            })
        }

        fn draw(&self, params: &mut [Param]) -> Result<(), PlayerError> {
            // SAFETY: private callers supply a terminated list, with live frame storage for
            // the entire synchronous call. No advanced control or concurrent rendering.
            let code = unsafe { (self.render)(self.raw.as_ptr(), params.as_mut_ptr()) };
            if code < 0 {
                return Err(self.handle.api.error("mpv_render_context_render", code));
            }
            Ok(())
        }

        /// `flipped` is for a target whose first row is at the bottom, as that of a window.
        /// `internal_format` is that of the target's texture, or 0.
        #[cfg(target_os = "linux")]
        pub(crate) fn draw_gl_as(
            &self,
            fbo: i32,
            [width, height]: [i32; 2],
            internal_format: i32,
            flipped: bool,
        ) -> Result<(), PlayerError> {
            let mut target = GlFbo {
                fbo,
                width,
                height,
                internal_format,
            };
            self.draw(&mut [
                Param::value(3, &mut target),             // OPENGL_FBO
                Param::value(4, &mut i32::from(flipped)), // FLIP_Y
                Param::value(12, &mut 0_i32),             // BLOCK_FOR_TARGET_TIME
                Param::END,
            ])
        }

        pub(crate) fn skip(&self) -> Result<(), PlayerError> {
            self.draw(&mut [
                Param::value(13, &mut 1_i32), // SKIP_RENDERING
                Param::value(12, &mut 0_i32),
                Param::END,
            ])
        }

        pub(crate) fn draw_rgb(
            &self,
            mut size: [i32; 2],
            mut stride: usize,
            pixels: &mut [u8],
        ) -> Result<(), PlayerError> {
            // MPV_RENDER_PARAM_SW_POINTER must be aligned to a pixel and writable for
            // the requested size. Cairo RGB24 is a native-endian word 0x00RRGGBB.
            if size.iter().any(|&v| v <= 0)
                || !stride.is_multiple_of(4)
                || stride / 4 < size[0] as usize
                || pixels.len() / stride < size[1] as usize
                || !pixels.as_ptr().cast::<u32>().is_aligned()
            {
                return Err(PlayerError::Platform("invalid mpv software surface".into()));
            }
            let format = if cfg!(target_endian = "little") {
                c"bgr0"
            } else {
                c"0rgb"
            };
            self.draw(&mut [
                Param::value(17, &mut size),
                Param::text(18, format),
                Param::value(19, &mut stride),
                Param {
                    kind: 20,
                    data: pixels.as_mut_ptr().cast(),
                },
                Param::value(12, &mut 0_i32),
                Param::END,
            ])
        }
    }

    impl Drop for Context {
        fn drop(&mut self) {
            // SAFETY: unique live context; unregister while callback storage is still valid.
            unsafe {
                (self.set_update)(self.raw.as_ptr(), None, ptr::null_mut());
                (self.free)(self.raw.as_ptr());
            }
        }
    }
}

fn cstr_or_empty(value: *const c_char) -> String {
    if value.is_null() {
        String::new()
    } else {
        // SAFETY: non-null NUL-terminated string owned by libmpv's event buffer.
        unsafe { CStr::from_ptr(value) }.to_string_lossy().into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_override_comes_first_and_duplicates_are_removed() {
        let override_path = PathBuf::from("/custom/libmpv");
        let dir = PathBuf::from("/app");
        let candidates = library_candidates(Some(&override_path), &[dir.clone(), dir.clone()]);
        assert_eq!(candidates[0], override_path);
        assert_eq!(candidates[1], dir.join(library_file_names()[0]));
        let unique: std::collections::HashSet<_> = candidates.iter().collect();
        assert_eq!(unique.len(), candidates.len());
        assert!(candidates.contains(&PathBuf::from(library_file_names()[0])));
    }

    #[test]
    fn empty_override_is_ignored() {
        let empty = PathBuf::new();
        let candidates = library_candidates(Some(&empty), &[]);
        assert_eq!(candidates[0], PathBuf::from(library_file_names()[0]));
    }

    #[test]
    fn find_library_skips_bare_names_and_missing_files() {
        let missing = PathBuf::from("/definitely/missing/libmpv-2.dll");
        let bare = PathBuf::from(library_file_names()[0]);
        assert_eq!(find_library(&[missing, bare]), None);
        let this_file = PathBuf::from(file!()).canonicalize().unwrap_or_else(|_| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("src")
                .join("mpv_ffi.rs")
        });
        assert_eq!(find_library(std::slice::from_ref(&this_file)), Some(this_file));
    }

    #[test]
    fn loading_a_missing_library_fails_cleanly() {
        let error = MpvApi::load(Path::new("/definitely/missing/libmpv-2.dll")).unwrap_err();
        assert!(matches!(error, PlayerError::LibraryLoad(_)));
    }

    #[test]
    fn interior_nul_is_rejected_before_ffi() {
        assert_eq!(c_string("a\0b").unwrap_err(), MPV_ERROR_INVALID_PARAMETER);
        assert!(status(-1).is_err());
        assert!(status(0).is_ok());
    }

    #[test]
    fn locale_can_be_forced_to_c() {
        assert!(ensure_c_numeric_locale());
    }

    #[test]
    fn gdk_backend_picks_the_native_display_param() {
        // RLX-03: the X11 backend passes `Display*`, native Wayland its `wl_display*`.
        let x11 = RenderDisplay::from_gdk_display_type("GdkX11Display");
        let wayland = RenderDisplay::from_gdk_display_type("GdkWaylandDisplay");
        assert_eq!(x11, Some(RenderDisplay::X11));
        assert_eq!(wayland, Some(RenderDisplay::Wayland));
        assert_eq!(
            x11.map(RenderDisplay::render_param),
            Some(MPV_RENDER_PARAM_X11_DISPLAY)
        );
        assert_eq!(
            wayland.map(RenderDisplay::render_param),
            Some(MPV_RENDER_PARAM_WL_DISPLAY)
        );
        // Other GDK backends (and a bare `GdkDisplay`) pass nothing: mpv then picks no interop.
        for other in ["GdkBroadwayDisplay", "GdkDisplay", "", "gdkx11display"] {
            assert_eq!(RenderDisplay::from_gdk_display_type(other), None, "{other}");
        }
    }

    #[test]
    fn render_param_constants_and_layout_match_render_h() {
        assert_eq!(MPV_RENDER_PARAM_INVALID, 0);
        assert_eq!(MPV_RENDER_PARAM_API_TYPE, 1);
        assert_eq!(MPV_RENDER_PARAM_OPENGL_INIT_PARAMS, 2);
        assert_eq!(MPV_RENDER_PARAM_OPENGL_FBO, 3);
        assert_eq!(MPV_RENDER_PARAM_FLIP_Y, 4);
        assert_eq!(MPV_RENDER_PARAM_DEPTH, 5);
        assert_eq!(MPV_RENDER_PARAM_X11_DISPLAY, 8);
        assert_eq!(MPV_RENDER_PARAM_WL_DISPLAY, 9);
        assert_eq!(MPV_RENDER_PARAM_DRM_DISPLAY_V2, 16);
        assert_eq!(std::mem::size_of::<MpvRenderParam>(), 16);
        assert_eq!(std::mem::size_of::<MpvOpenGlInitParams>(), 16);
        assert_eq!(std::mem::size_of::<MpvOpenGlFbo>(), 16);
        assert_eq!(std::mem::size_of::<DrmParams>(), 32);
    }
}
