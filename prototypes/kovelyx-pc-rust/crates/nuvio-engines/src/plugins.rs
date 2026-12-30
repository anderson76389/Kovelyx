//! Desktop plugin runtime (`features/plugins/runtime/*`): QuickJS execution of plugin JS
//! modules with the upstream JavaScript polyfills and native host bridges.
//!
//! Runtime slice 1: module execution (`getStreams`), settings layout (`onSettings`),
//! host functions (`console`, sleep, getters, result capture), native fetch, URL parsing,
//! and the main WebCrypto/CryptoJS primitives (random, digest, HMAC, PBKDF2, AES CBC/ECB/GCM).
//! Deferred: DOM/cheerio bridge (`__cheerio_*`) and RSA/ECDSA sign/verify.

use std::cell::RefCell;
use std::io::Read;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use aes::cipher::{BlockDecrypt, BlockDecryptMut, BlockEncrypt, BlockEncryptMut, KeyIvInit};
use aes::{Aes128, Aes192, Aes256};
use aes_gcm::aead::{Aead, KeyInit as GcmKeyInit};
use aes_gcm::{Aes128Gcm, Aes256Gcm, Nonce};
use base64::Engine;
use nuvio_core::plugins::{PluginRuntimeResult, PluginSubtitleResult};
use rand::RngCore;
use rquickjs::function::Rest;
use rquickjs::{Coerced, Context, Ctx, Function, Object, Runtime, Value};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha384, Sha512};
use tokio::sync::Semaphore;

pub const MAX_CONCURRENT_PLUGINS: usize = 10;
pub const PLUGIN_TIMEOUT_MS: u64 = 60_000;
const MAX_PLUGIN_TIMER_DELAY_MS: u64 = 60_000;
const MAX_FETCH_HEADER_VALUE_CHARS: usize = 8 * 1024;
const FETCH_TRUNCATION_SUFFIX: &str = "\n...[truncated]";
const DEFAULT_RAW_HTTP_RESPONSE_MAX_BYTES: usize = 1024 * 1024;

const POLYFILLS_JS: &str = include_str!("../assets/plugins/polyfills.js");
const CALL_JS: &str = include_str!("../assets/plugins/call.js");
const SETTINGS_CALL_JS: &str = include_str!("../assets/plugins/settings_call.js");

/// `__plugin_sleep` and `__native_fetch` are `asyncFunction`s upstream (`HostFunctions.kt`,
/// `FetchBridge.kt`): each returns a promise at once and settles it when its coroutine ends, so a
/// timer never blocks the script and the fetches a plugin starts together run together (TST-17).
/// Here each returns a promise whose resolver waits in `__plugin_pending` until the event loop in
/// [`run_plugin`] settles it by id; no JS value is held on the Rust side.
const EVENT_LOOP_PREFIX_JS: &str = r#"
var __plugin_pending = Object.create(null);
var __plugin_pending_next = 0;
globalThis.__plugin_settle = function(id, value) {
    var resolve = __plugin_pending[id];
    if (resolve === undefined) return;
    delete __plugin_pending[id];
    resolve(value);
};
function __plugin_async_call(start) {
    return new Promise(function(resolve) {
        var id = ++__plugin_pending_next;
        __plugin_pending[id] = resolve;
        start(id);
    });
}
globalThis.__plugin_sleep = function(ms) {
    var args = arguments;
    return __plugin_async_call(function(id) {
        __plugin_timer_start.apply(null, [id].concat(Array.prototype.slice.call(args)));
    });
};
globalThis.__native_fetch = function() {
    var args = arguments;
    return __plugin_async_call(function(id) {
        __plugin_fetch_start.apply(null, [id].concat(Array.prototype.slice.call(args)));
    });
};
"#;

/// The IO pool the fetches of every plugin share: upstream runs `httpRequestRaw` on
/// `Dispatchers.IO`, 64 threads by default.
const MAX_CONCURRENT_PLUGIN_FETCHES: usize = 64;

static PLUGIN_FETCH_SEMAPHORE: OnceLock<Arc<Semaphore>> = OnceLock::new();

fn fetch_semaphore() -> Arc<Semaphore> {
    Arc::clone(PLUGIN_FETCH_SEMAPHORE.get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_PLUGIN_FETCHES))))
}

/// Runs one blocking fetch off the script's thread: on the Tokio blocking pool when a runtime
/// is current (the app, `execute_plugin`), else on a thread of its own.
fn spawn_fetch_worker(work: impl FnOnce() + Send + 'static) {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            let permits = fetch_semaphore();
            handle.spawn(async move {
                let _permit = permits.acquire_owned().await;
                let _ = tokio::task::spawn_blocking(work).await;
            });
        }
        Err(_) => {
            std::thread::spawn(work);
        }
    }
}

/// What a plugin is waiting for: its timers and its fetches in flight.
struct PendingWork {
    /// `(due, order, id)`: timers with the same due time fire in the order they were set.
    timers: Vec<(Instant, u64, f64)>,
    order: u64,
    fetches_in_flight: usize,
    results_tx: std::sync::mpsc::Sender<(f64, String)>,
    results_rx: std::sync::mpsc::Receiver<(f64, String)>,
}

/// The next thing that settles one of the plugin's promises.
#[derive(Debug, PartialEq)]
enum LoopEvent {
    Timer(f64),
    Fetch(f64, String),
    /// Nothing is pending: a promise still unsettled can never settle.
    Idle,
    /// The plugin's time is up.
    Deadline,
}

impl PendingWork {
    fn new() -> Self {
        let (results_tx, results_rx) = std::sync::mpsc::channel();
        Self {
            timers: Vec::new(),
            order: 0,
            fetches_in_flight: 0,
            results_tx,
            results_rx,
        }
    }

    fn add_timer(&mut self, id: f64, delay_ms: u64) {
        self.order += 1;
        self.timers
            .push((Instant::now() + Duration::from_millis(delay_ms), self.order, id));
    }

    fn take_due_timer(&mut self, now: Instant) -> Option<f64> {
        let (index, _) = self
            .timers
            .iter()
            .enumerate()
            .filter(|(_, (due, _, _))| *due <= now)
            .min_by_key(|(_, (due, order, _))| (*due, *order))?;
        Some(self.timers.remove(index).2)
    }

    fn next_timer_due(&self) -> Option<Instant> {
        self.timers.iter().map(|(due, _, _)| *due).min()
    }

    /// Waits for the next event: a finished fetch, a due timer, the deadline, or none left.
    fn next_event(&mut self, deadline: Instant) -> LoopEvent {
        loop {
            if let Ok((id, response)) = self.results_rx.try_recv() {
                self.fetches_in_flight = self.fetches_in_flight.saturating_sub(1);
                return LoopEvent::Fetch(id, response);
            }
            let now = Instant::now();
            if now >= deadline {
                return LoopEvent::Deadline;
            }
            if let Some(id) = self.take_due_timer(now) {
                return LoopEvent::Timer(id);
            }
            if self.timers.is_empty() && self.fetches_in_flight == 0 {
                return LoopEvent::Idle;
            }
            let wake = self.next_timer_due().map_or(deadline, |due| due.min(deadline));
            let wait = wake.saturating_duration_since(now);
            if self.fetches_in_flight > 0 {
                if let Ok((id, response)) = self.results_rx.recv_timeout(wait) {
                    self.fetches_in_flight = self.fetches_in_flight.saturating_sub(1);
                    return LoopEvent::Fetch(id, response);
                }
            } else {
                std::thread::sleep(wait);
            }
        }
    }
}

static PLUGIN_SEMAPHORE: OnceLock<Semaphore> = OnceLock::new();

fn semaphore() -> &'static Semaphore {
    PLUGIN_SEMAPHORE.get_or_init(|| Semaphore::new(MAX_CONCURRENT_PLUGINS))
}

/// `PluginRuntime.executePlugin`.
#[allow(clippy::too_many_arguments)]
pub async fn execute_plugin(
    code: String,
    tmdb_id: String,
    media_type: String,
    season: Option<i32>,
    episode: Option<i32>,
    scraper_id: String,
    scraper_settings_json: Option<String>,
    tmdb_api_key: Option<String>,
) -> Vec<PluginRuntimeResult> {
    let Ok(_permit) = semaphore().acquire().await else {
        return Vec::new();
    };
    let task = tokio::task::spawn_blocking(move || {
        let settings_json = scraper_settings_json.unwrap_or_else(|| "{}".into());
        let settings_map: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&settings_json).unwrap_or_default();
        let settings_json = serde_json::Value::Object(settings_map).to_string();
        let call_args = serde_json::json!({
            "tmdbId": tmdb_id,
            "mediaType": media_type,
            "season": season,
            "episode": episode,
        })
        .to_string();
        match run_plugin(
            &code,
            &scraper_id,
            &settings_json,
            &call_args,
            tmdb_api_key.as_deref().unwrap_or(""),
            CallKind::Execute,
        ) {
            Ok(Some(raw)) => parse_json_results(&raw),
            _ => Vec::new(),
        }
    });
    match tokio::time::timeout(Duration::from_millis(PLUGIN_TIMEOUT_MS), task).await {
        Ok(Ok(results)) => results,
        _ => Vec::new(),
    }
}

/// `PluginRuntime.getPluginSettingsLayout`: returns the captured `onSettings()` JSON or `None`.
pub async fn get_plugin_settings_layout(
    code: String,
    scraper_id: String,
    tmdb_api_key: Option<String>,
) -> Option<String> {
    let _permit = semaphore().acquire().await.ok()?;
    let task = tokio::task::spawn_blocking(move || {
        run_plugin(
            &code,
            &scraper_id,
            "{}",
            "{}",
            tmdb_api_key.as_deref().unwrap_or(""),
            CallKind::Settings,
        )
        .ok()
        .flatten()
        .filter(|value| value != "[]" && !value.is_empty())
    });
    tokio::time::timeout(Duration::from_millis(PLUGIN_TIMEOUT_MS), task)
        .await
        .ok()?
        .ok()?
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CallKind {
    Execute,
    Settings,
}

fn run_plugin(
    code: &str,
    scraper_id: &str,
    settings_json: &str,
    call_args_json: &str,
    tmdb_api_key: &str,
    kind: CallKind,
) -> Result<Option<String>, String> {
    run_plugin_until(
        code,
        scraper_id,
        settings_json,
        call_args_json,
        tmdb_api_key,
        kind,
        Instant::now() + Duration::from_millis(PLUGIN_TIMEOUT_MS),
    )
}

/// [`run_plugin`] with its deadline passed in. The script runs, then its event loop: queued
/// jobs, then each due timer and each finished fetch settle their promise, until the result is
/// captured, nothing is left to wait for, or the deadline passes.
fn run_plugin_until(
    code: &str,
    scraper_id: &str,
    settings_json: &str,
    call_args_json: &str,
    tmdb_api_key: &str,
    kind: CallKind,
    deadline: Instant,
) -> Result<Option<String>, String> {
    let runtime = Runtime::new().map_err(|error| error.to_string())?;
    runtime.set_max_stack_size(4 * 1024 * 1024);
    runtime.set_memory_limit(256 * 1024 * 1024);
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
    let context = Context::full(&runtime).map_err(|error| error.to_string())?;
    context.with(|ctx| {
        let captured: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        let pending = Rc::new(RefCell::new(PendingWork::new()));
        register_host(
            &ctx,
            scraper_id,
            settings_json,
            call_args_json,
            tmdb_api_key,
            &captured,
            &pending,
        )
        .map_err(|error| error.to_string())?;
        ctx.eval::<(), _>(EVENT_LOOP_PREFIX_JS)
            .map_err(|error| error.to_string())?;
        ctx.eval::<(), _>(POLYFILLS_JS)
            .map_err(|error| error.to_string())?;
        let wrapped = format!(
            "var module = {{ exports: {{}} }};\nvar exports = module.exports;\n(function() {{\n{code}\n}})();\n"
        );
        ctx.eval::<(), _>(wrapped.as_bytes())
            .map_err(|error| error.to_string())?;
        let script = match kind {
            CallKind::Execute => CALL_JS,
            CallKind::Settings => SETTINGS_CALL_JS,
        };
        ctx.eval::<(), _>(script)
            .map_err(|error| error.to_string())?;
        loop {
            // A job that throws stops the drain; the next call goes on with the jobs left
            // (an interrupt at the deadline ends the loop below).
            let _ = ctx.drain_jobs();
            if captured.borrow().is_some() {
                break;
            }
            let event = pending.borrow_mut().next_event(deadline);
            let settle = |arguments: (f64, Option<String>)| -> Result<(), String> {
                let settle: Function = ctx.globals().get("__plugin_settle").map_err(|error| error.to_string())?;
                match arguments {
                    (id, Some(response)) => settle.call::<_, ()>((id, response)),
                    (id, None) => settle.call::<_, ()>((id,)),
                }
                .map_err(|error| error.to_string())
            };
            match event {
                LoopEvent::Timer(id) => settle((id, None))?,
                LoopEvent::Fetch(id, response) => settle((id, Some(response)))?,
                LoopEvent::Idle | LoopEvent::Deadline => break,
            }
        }
        Ok(captured.borrow_mut().take())
    })
}

fn js_string<'js>(value: &Value<'js>) -> String {
    value
        .get::<Coerced<String>>()
        .map(|coerced| coerced.0)
        .unwrap_or_default()
}

pub(crate) fn arg_string<'js>(args: &[Value<'js>], index: usize) -> String {
    args.get(index).map(js_string).unwrap_or_default()
}

/// `args.getOrNull(index)?.toString()`: `None` for a missing, `null` or `undefined` argument.
fn arg_opt_string<'js>(args: &[Value<'js>], index: usize) -> Option<String> {
    args.get(index)
        .filter(|value| !value.is_undefined() && !value.is_null())
        .map(js_string)
}

fn arg_f64<'js>(args: &[Value<'js>], index: usize) -> f64 {
    args.get(index)
        .and_then(|value| value.get::<f64>().ok())
        .unwrap_or(0.0)
}

fn arg_bool<'js>(args: &[Value<'js>], index: usize, default: bool) -> bool {
    args.get(index)
        .and_then(|value| value.get::<bool>().ok())
        .unwrap_or(default)
}

fn clamped_plugin_sleep_ms(requested_ms: f64, remaining_ms: u64) -> u64 {
    let requested = if requested_ms.is_finite() && requested_ms > 0.0 {
        (requested_ms.floor() as u64).min(MAX_PLUGIN_TIMER_DELAY_MS)
    } else {
        0
    };
    requested.min(remaining_ms)
}

fn register_host<'js>(
    ctx: &Ctx<'js>,
    scraper_id: &str,
    settings_json: &str,
    call_args_json: &str,
    tmdb_api_key: &str,
    captured: &Rc<RefCell<Option<String>>>,
    pending: &Rc<RefCell<PendingWork>>,
) -> rquickjs::Result<()> {
    let globals = ctx.globals();
    let scraper_id = scraper_id.to_owned();
    let settings_json = settings_json.to_owned();
    let call_args_json = call_args_json.to_owned();
    let tmdb_api_key = tmdb_api_key.to_owned();

    globals.set(
        "__get_scraper_id",
        Function::new(ctx.clone(), move || scraper_id.clone())?,
    )?;
    globals.set(
        "__get_scraper_settings",
        Function::new(ctx.clone(), {
            let settings_json = settings_json.clone();
            move || settings_json.clone()
        })?,
    )?;
    globals.set(
        "__get_call_args",
        Function::new(ctx.clone(), {
            let call_args_json = call_args_json.clone();
            move || call_args_json.clone()
        })?,
    )?;
    globals.set(
        "__get_tmdb_api_key",
        Function::new(ctx.clone(), move || tmdb_api_key.clone())?,
    )?;
    globals.set(
        "__capture_result",
        Function::new(ctx.clone(), {
            let captured = Rc::clone(captured);
            move |args: Rest<Value>| -> Option<String> {
                let value = args.0.first().map(js_string).unwrap_or_else(|| "[]".into());
                *captured.borrow_mut() = Some(value);
                None
            }
        })?,
    )?;
    globals.set(
        "__plugin_timer_start",
        Function::new(ctx.clone(), {
            let pending = Rc::clone(pending);
            move |args: Rest<Value>| -> Option<String> {
                // `(args[0] as? Number)?.toLong()?.coerceIn(0, MAX_PLUGIN_TIMER_DELAY_MS) ?: 0`.
                let delay = clamped_plugin_sleep_ms(arg_f64(&args.0, 1), u64::MAX);
                pending.borrow_mut().add_timer(arg_f64(&args.0, 0), delay);
                None
            }
        })?,
    )?;
    globals.set(
        "__plugin_fetch_start",
        Function::new(ctx.clone(), {
            let pending = Rc::clone(pending);
            move |args: Rest<Value>| -> Option<String> {
                let id = arg_f64(&args.0, 0);
                // `FetchBridge.kt:27-32`: a missing (null or undefined) argument takes its default.
                let url = arg_opt_string(&args.0, 1).unwrap_or_default();
                let method = arg_opt_string(&args.0, 2).unwrap_or_else(|| "GET".into());
                let headers_json = arg_opt_string(&args.0, 3).unwrap_or_else(|| "{}".into());
                let body_kind = arg_opt_string(&args.0, 4).unwrap_or_else(|| "none".into());
                let body = arg_opt_string(&args.0, 5).unwrap_or_default();
                let follow_redirects = arg_bool(&args.0, 6, true);
                let mut pending = pending.borrow_mut();
                pending.fetches_in_flight += 1;
                let results = pending.results_tx.clone();
                spawn_fetch_worker(move || {
                    let response =
                        native_fetch(&url, &method, &headers_json, &body_kind, &body, follow_redirects);
                    // The plugin may have ended already: nobody listens any more.
                    let _ = results.send((id, response));
                });
                None
            }
        })?,
    )?;
    globals.set(
        "__parse_url",
        Function::new(ctx.clone(), |args: Rest<Value>| -> String {
            parse_url_json(&arg_string(&args.0, 0))
        })?,
    )?;

    let console = Object::new(ctx.clone())?;
    for name in ["log", "error", "warn", "info", "debug"] {
        let name = name.to_owned();
        let key = name.clone();
        console.set(
            key.as_str(),
            Function::new(ctx.clone(), move |_args: Rest<Value>| -> Option<String> {
                // Never log plugin arguments: they may contain stream URLs or tokens.
                log::debug!("plugin console.{name} message");
                None
            })?,
        )?;
    }
    globals.set("console", console)?;
    register_crypto(ctx, &globals)?;
    crate::plugins_dom::register_dom(ctx, &globals)?;
    Ok(())
}

fn register_crypto<'js>(ctx: &Ctx<'js>, globals: &Object<'js>) -> rquickjs::Result<()> {
    globals.set(
        "__crypto_get_random_values_hex",
        Function::new(ctx.clone(), |args: Rest<Value>| -> String {
            let length = arg_f64(&args.0, 0).max(0.0) as usize;
            let mut bytes = vec![0u8; length.min(1024 * 1024)];
            rand::rngs::OsRng.fill_bytes(&mut bytes);
            hex_encode(&bytes)
        })?,
    )?;
    globals.set(
        "__crypto_digest_hex_raw",
        Function::new(ctx.clone(), |args: Rest<Value>| -> String {
            let algorithm = arg_string(&args.0, 0);
            let data = hex_decode(&arg_string(&args.0, 1));
            match digest(&algorithm, &data) {
                Some(bytes) => hex_encode(&bytes),
                None => String::new(),
            }
        })?,
    )?;
    globals.set(
        "__crypto_hmac_hex_raw",
        Function::new(ctx.clone(), |args: Rest<Value>| -> String {
            let algorithm = arg_string(&args.0, 0);
            let key = hex_decode(&arg_string(&args.0, 1));
            let data = hex_decode(&arg_string(&args.0, 2));
            match hmac_digest(&algorithm, &key, &data) {
                Some(bytes) => hex_encode(&bytes),
                None => String::new(),
            }
        })?,
    )?;
    globals.set(
        "__crypto_pbkdf2_hex",
        Function::new(ctx.clone(), |args: Rest<Value>| -> String {
            let password = hex_decode(&arg_string(&args.0, 0));
            let salt = hex_decode(&arg_string(&args.0, 1));
            let iterations = arg_f64(&args.0, 2).max(1.0) as u32;
            let key_size_bits = arg_f64(&args.0, 3).max(8.0) as usize;
            let algorithm = arg_string(&args.0, 4);
            match pbkdf2(&password, &salt, iterations, key_size_bits, &algorithm) {
                Some(bytes) => hex_encode(&bytes),
                None => String::new(),
            }
        })?,
    )?;
    globals.set(
        "__crypto_aes_encrypt_hex",
        Function::new(ctx.clone(), |args: Rest<Value>| -> String {
            let mode = arg_string(&args.0, 0);
            let key = hex_decode(&arg_string(&args.0, 1));
            let iv = hex_decode(&arg_string(&args.0, 2));
            let data = hex_decode(&arg_string(&args.0, 3));
            aes_encrypt(&mode, &key, &iv, &data)
                .map(|bytes| hex_encode(&bytes))
                .unwrap_or_default()
        })?,
    )?;
    globals.set(
        "__crypto_aes_decrypt_hex",
        Function::new(ctx.clone(), |args: Rest<Value>| -> String {
            let mode = arg_string(&args.0, 0);
            let key = hex_decode(&arg_string(&args.0, 1));
            let iv = hex_decode(&arg_string(&args.0, 2));
            let data = hex_decode(&arg_string(&args.0, 3));
            aes_decrypt(&mode, &key, &iv, &data)
                .map(|bytes| hex_encode(&bytes))
                .unwrap_or_default()
        })?,
    )?;
    globals.set(
        "__crypto_sign_hex",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> rquickjs::Result<String> {
                let algorithm = arg_string(&args.0, 0);
                let private_key = hex_decode(&arg_string(&args.0, 1));
                let data = hex_decode(&arg_string(&args.0, 2));
                match sign_data(&algorithm, &private_key, &data) {
                    Ok(bytes) => Ok(hex_encode(&bytes)),
                    Err(message) => Err(rquickjs::Exception::throw_message(&ctx, &message)),
                }
            },
        )?,
    )?;
    globals.set(
        "__crypto_verify_hex",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> rquickjs::Result<bool> {
                let algorithm = arg_string(&args.0, 0);
                let public_key = hex_decode(&arg_string(&args.0, 1));
                let signature = hex_decode(&arg_string(&args.0, 2));
                let data = hex_decode(&arg_string(&args.0, 3));
                verify_signature(&algorithm, &public_key, &signature, &data)
                    .map_err(|message| rquickjs::Exception::throw_message(&ctx, &message))
            },
        )?,
    )?;
    // Legacy string/hex bridges (`CryptoBridge.kt:85-128`).
    globals.set(
        "__crypto_digest_hex",
        Function::new(ctx.clone(), |args: Rest<Value>| -> String {
            let algorithm = arg_string(&args.0, 0);
            let data = arg_string(&args.0, 1);
            digest(&algorithm, data.as_bytes())
                .map(|bytes| hex_encode(&bytes))
                .unwrap_or_default()
        })?,
    )?;
    globals.set(
        "__crypto_hmac_hex",
        Function::new(ctx.clone(), |args: Rest<Value>| -> String {
            let algorithm = arg_string(&args.0, 0);
            let key = arg_string(&args.0, 1);
            let data = arg_string(&args.0, 2);
            hmac_digest(&algorithm, key.as_bytes(), data.as_bytes())
                .map(|bytes| hex_encode(&bytes))
                .unwrap_or_default()
        })?,
    )?;
    globals.set(
        "__crypto_base64_encode",
        Function::new(ctx.clone(), |args: Rest<Value>| -> String {
            base64::engine::general_purpose::STANDARD.encode(arg_string(&args.0, 0).as_bytes())
        })?,
    )?;
    globals.set(
        "__crypto_base64_decode",
        Function::new(ctx.clone(), |args: Rest<Value>| -> String {
            let raw = arg_string(&args.0, 0);
            let mut normalized: String = raw
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>()
                .replace('-', "+")
                .replace('_', "/");
            let padding = (4 - normalized.len() % 4) % 4;
            normalized.extend(std::iter::repeat_n('=', padding));
            base64::engine::general_purpose::STANDARD
                .decode(normalized)
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_default()
        })?,
    )?;
    globals.set(
        "__crypto_utf8_to_hex",
        Function::new(ctx.clone(), |args: Rest<Value>| -> String {
            hex_encode(arg_string(&args.0, 0).as_bytes())
        })?,
    )?;
    globals.set(
        "__crypto_hex_to_utf8",
        Function::new(ctx.clone(), |args: Rest<Value>| -> String {
            String::from_utf8_lossy(&hex_decode(&arg_string(&args.0, 0))).into_owned()
        })?,
    )?;
    Ok(())
}

fn fetch_error_json(url: &str, message: &str) -> String {
    serde_json::json!({
        "ok": false,
        "status": 0,
        "statusText": message,
        "url": url,
        "body": "",
        "bodyBase64": "",
        "headers": {},
    })
    .to_string()
}

fn fetch_client() -> &'static reqwest::blocking::Client {
    static CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            // `httpRequestRaw` runs on the desktop OkHttp client, which resolves IPv4 first.
            .dns_resolver(nuvio_net::ipv4_first::Ipv4FirstResolver::system())
            .connect_timeout(Duration::from_secs(60))
            // reqwest's blocking timeout wraps each wait (response head and each body read),
            // matching OkHttp's 60 s connect/read/write limits without a total transfer cap.
            .timeout(Duration::from_secs(60))
            // `perform_native_fetch` follows redirects itself, with OkHttp's rules.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new())
    })
}

/// OkHttp `RetryAndFollowUpInterceptor.MAX_FOLLOW_UPS`.
const MAX_FOLLOW_UPS: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
struct FetchRequest {
    method: String,
    url: reqwest::Url,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
}

impl FetchRequest {
    fn send(&self) -> Result<reqwest::blocking::Response, String> {
        let method = reqwest::Method::from_bytes(self.method.as_bytes())
            .map_err(|_| format!("Invalid HTTP method: {}", self.method))?;
        let mut builder = fetch_client().request(method, self.url.clone());
        for (key, value) in &self.headers {
            let name = reqwest::header::HeaderName::from_bytes(key.as_bytes())
                .map_err(|_| format!("Invalid header name: {key}"))?;
            let header_value = reqwest::header::HeaderValue::from_str(value)
                .map_err(|_| format!("Invalid header value for {key}"))?;
            builder = builder.header(name, header_value);
        }
        if let Some(body) = &self.body {
            builder = builder.body(body.clone());
        }
        builder.send().map_err(|error| error.without_url().to_string())
    }

    /// OkHttp `RetryAndFollowUpInterceptor.buildRedirectRequest`: the request a redirect leads to,
    /// if any. The plugin's headers go along unchanged, `Referer` and `Cookie` included (link pages
    /// check them, TST-37); only `Authorization` stays behind when the host changes.
    fn redirected(&self, status: u16, location: Option<&str>) -> Option<Self> {
        if !matches!(status, 300..=303 | 307 | 308) {
            return None;
        }
        let url = self.url.join(location?).ok()?;
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        let mut next = Self { url, ..self.clone() };
        let mut drop_header = |name: &str| next.headers.retain(|(key, _)| !key.eq_ignore_ascii_case(name));
        if self.url.origin() != next.url.origin() {
            drop_header("Authorization");
        }
        let permits_body = !matches!(self.method.as_str(), "GET" | "HEAD");
        let keeps_method = matches!(status, 307 | 308);
        if permits_body && !keeps_method {
            for name in ["Transfer-Encoding", "Content-Length", "Content-Type"] {
                drop_header(name);
            }
            // `redirectsToGet` / `redirectsWithBody`: only PROPFIND keeps its method, and its body.
            if self.method != "PROPFIND" {
                next.method = "GET".into();
                next.body = None;
            }
        }
        Some(next)
    }
}

/// `FetchBridge.parseHeaders`: invalid JSON/non-primitive values collapse to an empty map;
/// null primitives are skipped; insertion order is preserved.
fn parse_fetch_headers(headers_json: &str) -> Vec<(String, String)> {
    let Ok(serde_json::Value::Object(object)) = serde_json::from_str::<serde_json::Value>(headers_json)
    else {
        return Vec::new();
    };
    let mut headers = Vec::new();
    for (key, value) in object {
        match value {
            serde_json::Value::Null => {}
            serde_json::Value::String(text) => headers.push((key, text)),
            serde_json::Value::Number(number) => headers.push((key, number.to_string())),
            serde_json::Value::Bool(flag) => headers.push((key, flag.to_string())),
            serde_json::Value::Array(_) | serde_json::Value::Object(_) => return Vec::new(),
        }
    }
    headers
}

/// OkHttp `Request.Builder.header`: replaces existing values with the same name ignoring case.
fn set_header(headers: &mut Vec<(String, String)>, key: &str, value: &str) {
    headers.retain(|(existing, _)| !existing.eq_ignore_ascii_case(key));
    headers.push((key.to_owned(), value.to_owned()));
}

fn find_header_ignore_case<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn request_allows_body(method: &str) -> bool {
    matches!(
        method.to_uppercase().as_str(),
        "POST" | "PUT" | "PATCH" | "DELETE"
    )
}

/// `FetchBridge.truncateString`: UTF-16 code-unit semantics with the truncation suffix.
fn truncate_fetch_string(value: &str, max_chars: usize) -> String {
    let units: Vec<u16> = value.encode_utf16().collect();
    if units.len() <= max_chars {
        return value.to_owned();
    }
    let suffix_units: Vec<u16> = FETCH_TRUNCATION_SUFFIX.encode_utf16().collect();
    if max_chars <= suffix_units.len() {
        return String::from_utf16_lossy(&suffix_units[..max_chars]);
    }
    let end = max_chars - suffix_units.len();
    let mut out = String::from_utf16_lossy(&units[..end]);
    out.push_str(FETCH_TRUNCATION_SUFFIX);
    out
}

fn response_charset(content_type: &str) -> Option<&'static encoding_rs::Encoding> {
    let lower = content_type.to_lowercase();
    for parameter in lower.split(';').skip(1) {
        let parameter = parameter.trim();
        if let Some(value) = parameter.strip_prefix("charset=") {
            let label = value.trim().trim_matches('"').trim_matches('\'');
            return encoding_rs::Encoding::for_label(label.as_bytes());
        }
    }
    None
}

fn decode_response_body(bytes: &[u8], charset: Option<&'static encoding_rs::Encoding>) -> String {
    match charset {
        Some(encoding) => encoding.decode(bytes).0.into_owned(),
        None => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn response_status_text(response: &reqwest::blocking::Response) -> String {
    if let Some(reason) = response.extensions().get::<hyper::ext::ReasonPhrase>() {
        return String::from_utf8_lossy(reason.as_bytes()).into_owned();
    }
    match response.version() {
        reqwest::Version::HTTP_10 | reqwest::Version::HTTP_11 => {
            response.status().canonical_reason().unwrap_or("").to_owned()
        }
        // OkHttp `response.message` is empty for HTTP/2.
        _ => String::new(),
    }
}

fn perform_native_fetch(
    url: &str,
    method: &str,
    headers_json: &str,
    body_kind: &str,
    body: &str,
    follow_redirects: bool,
) -> Result<String, String> {
    let mut headers = parse_fetch_headers(headers_json);
    // Case-sensitive check matches FetchBridge.kt:63.
    if !headers.iter().any(|(key, _)| key == "User-Agent") {
        set_header(
            &mut headers,
            "User-Agent",
            &nuvio_core::app_user_agent::plugin_fetch_user_agent(),
        );
    }
    let body_bytes = match body_kind {
        "base64" => Some(
            base64::engine::general_purpose::STANDARD
                .decode(body)
                .map_err(|_| "Invalid base64 fetch body".to_owned())?,
        ),
        "none" | "text" => None,
        other => return Err(format!("Unsupported fetch body kind: {other}")),
    };
    let sanitized: Vec<(String, String)> = headers
        .into_iter()
        .filter(|(key, _)| !key.eq_ignore_ascii_case("Accept-Encoding"))
        .collect();
    let normalized_method = {
        let trimmed = method.trim().to_uppercase();
        if trimmed.is_empty() {
            "GET".to_owned()
        } else {
            trimmed
        }
    };
    let encoded_url = nuvio_core::plugins::encode_unsafe_http_url_characters(url);
    let request_url = reqwest::Url::parse(&encoded_url).map_err(|error| error.to_string())?;
    let mut request_headers: Vec<(String, String)> = Vec::new();
    for (key, value) in &sanitized {
        if !key.trim().is_empty() && !value.trim().is_empty() {
            set_header(&mut request_headers, key, value);
        }
    }
    let allows_body = request_allows_body(&normalized_method);
    let mut request_body: Option<Vec<u8>> = None;
    if allows_body {
        let content_type = find_header_ignore_case(&sanitized, "Content-Type")
            .unwrap_or(if normalized_method == "POST" {
                "application/x-www-form-urlencoded"
            } else {
                "application/json"
            })
            .to_owned();
        if find_header_ignore_case(&request_headers, "Content-Type").is_none() {
            set_header(&mut request_headers, "Content-Type", &content_type);
        }
        request_body = Some(body_bytes.unwrap_or_else(|| body.as_bytes().to_vec()));
    }
    let mut request = FetchRequest {
        method: normalized_method,
        url: request_url,
        headers: request_headers,
        body: request_body,
    };
    let mut follow_ups = 0;
    let response = loop {
        let response = request.send()?;
        let next = follow_redirects
            .then(|| {
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned());
                request.redirected(response.status().as_u16(), location.as_deref())
            })
            .flatten();
        let Some(next) = next else { break response };
        follow_ups += 1;
        if follow_ups > MAX_FOLLOW_UPS {
            return Err(format!("Too many follow-up requests: {follow_ups}"));
        }
        request = next;
    };
    let status = response.status();
    let final_url = response.url().to_string();
    let status_text = response_status_text(&response);
    // OkHttp `headers.toMultimap()` joins repeated names with ","; keys are lowercased.
    let mut response_headers: Vec<(String, Vec<String>)> = Vec::new();
    for (name, value) in response.headers() {
        let lower = name.as_str().to_lowercase();
        let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
        if let Some((_, values)) = response_headers.iter_mut().find(|(key, _)| key == &lower) {
            values.push(value);
        } else {
            response_headers.push((lower, vec![value]));
        }
    }
    let mut headers_json = serde_json::Map::new();
    for (name, values) in response_headers {
        headers_json.insert(
            name,
            serde_json::Value::String(truncate_fetch_string(
                &values.join(","),
                MAX_FETCH_HEADER_VALUE_CHARS,
            )),
        );
    }
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let charset = response_charset(&content_type);
    let mut response = response;
    let mut bytes = Vec::with_capacity(16 * 1024);
    let mut remaining = DEFAULT_RAW_HTTP_RESPONSE_MAX_BYTES;
    let mut buffer = [0u8; 8192];
    while remaining > 0 {
        let want = buffer.len().min(remaining);
        let read = response
            .read(&mut buffer[..want])
            .map_err(|_| "Failed to read response body".to_owned())?;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..read]);
        remaining -= read;
    }
    let mut truncated = false;
    if remaining == 0 {
        let mut extra = [0u8; 1];
        let read = response
            .read(&mut extra)
            .map_err(|_| "Failed to read response body".to_owned())?;
        truncated = read > 0;
    }
    let mut decoded = decode_response_body(&bytes, charset);
    if truncated {
        decoded.push_str(FETCH_TRUNCATION_SUFFIX);
    }
    // `RawHttpResponse.bodyBytes` defaults to `body.encodeToByteArray()` (UTF-8 of the decoded
    // body including the truncation suffix), not the raw response bytes.
    let body_base64 = base64::engine::general_purpose::STANDARD.encode(decoded.as_bytes());
    Ok(serde_json::json!({
        "ok": (200..300).contains(&status.as_u16()),
        "status": status.as_u16(),
        "statusText": status_text,
        "url": final_url,
        "body": decoded,
        "bodyBase64": body_base64,
        "headers": headers_json,
    })
    .to_string())
}

fn native_fetch(
    url: &str,
    method: &str,
    headers_json: &str,
    body_kind: &str,
    body: &str,
    follow_redirects: bool,
) -> String {
    match perform_native_fetch(url, method, headers_json, body_kind, body, follow_redirects) {
        Ok(response) => response,
        Err(message) => fetch_error_json(url, &message),
    }
}

fn parse_url_json(url_string: &str) -> String {
    let empty = serde_json::json!({
        "protocol": "",
        "host": "",
        "hostname": "",
        "port": "",
        "pathname": "/",
        "search": "",
        "hash": "",
    });
    let Ok(parsed) = url::Url::parse(url_string) else {
        return empty.to_string();
    };
    let default_port = match parsed.scheme() {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    };
    let port = parsed.port();
    let non_default = port.is_some() && port != default_port;
    let host = parsed.host_str().unwrap_or("").to_owned();
    serde_json::json!({
        "protocol": format!("{}:", parsed.scheme()),
        "host": if non_default { format!("{host}:{}", port.unwrap()) } else { host.clone() },
        "hostname": host,
        "port": if non_default { port.unwrap().to_string() } else { String::new() },
        "pathname": if parsed.path().is_empty() { "/" } else { parsed.path() },
        "search": parsed.query().map(|q| format!("?{q}")).unwrap_or_default(),
        "hash": parsed.fragment().map(|f| format!("#{f}")).unwrap_or_default(),
    })
    .to_string()
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0F) as usize] as char);
    }
    out
}

fn hex_decode(value: &str) -> Vec<u8> {
    let filtered: Vec<u8> = value.bytes().filter(|byte| byte.is_ascii_hexdigit()).collect();
    let mut bytes = Vec::with_capacity(filtered.len() / 2);
    for pair in filtered.chunks(2) {
        if pair.len() < 2 {
            break;
        }
        let text = std::str::from_utf8(pair).unwrap_or("");
        if let Ok(byte) = u8::from_str_radix(text, 16) {
            bytes.push(byte);
        }
    }
    bytes
}

fn normalize_hash(algorithm: &str) -> String {
    algorithm
        .to_uppercase()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect()
}

fn digest(algorithm: &str, data: &[u8]) -> Option<Vec<u8>> {
    match normalize_hash(algorithm).as_str() {
        "MD5" => Some(md5::compute(data).0.to_vec()),
        "SHA1" => {
            use sha1::Digest as _;
            Some(Sha1::digest(data).to_vec())
        }
        "SHA256" => Some(Sha256::digest(data).to_vec()),
        "SHA384" => Some(Sha384::digest(data).to_vec()),
        "SHA512" => Some(Sha512::digest(data).to_vec()),
        _ => None,
    }
}

fn hmac_digest(algorithm: &str, key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let normalized = normalize_hash(algorithm);
    let block_size = match normalized.as_str() {
        "MD5" | "SHA1" | "SHA256" => 64,
        "SHA384" | "SHA512" => 128,
        _ => return None,
    };
    let key = if key.len() > block_size {
        digest(&normalized, key)?
    } else {
        key.to_vec()
    };
    let mut padded = vec![0u8; block_size];
    padded[..key.len()].copy_from_slice(&key);
    let mut inner: Vec<u8> = padded.iter().map(|byte| byte ^ 0x36).collect();
    inner.extend_from_slice(data);
    let inner_hash = digest(&normalized, &inner)?;
    let mut outer: Vec<u8> = padded.iter().map(|byte| byte ^ 0x5c).collect();
    outer.extend_from_slice(&inner_hash);
    digest(&normalized, &outer)
}

fn cbc_encrypt<C>(key: &[u8], iv: &[u8], data: &[u8]) -> Option<Vec<u8>>
where
    C: aes::cipher::BlockCipher + aes::cipher::KeyInit + aes::cipher::BlockEncryptMut,
    cbc::Encryptor<C>: aes::cipher::KeyIvInit + aes::cipher::BlockEncryptMut,
{
    let mut buffer = data.to_vec();
    let encryptor = cbc::Encryptor::<C>::new_from_slices(key, iv).ok()?;
    let len = encryptor
        .encrypt_padded_mut::<aes::cipher::block_padding::NoPadding>(&mut buffer, data.len())
        .ok()?
        .len();
    buffer.truncate(len);
    Some(buffer)
}

fn cbc_decrypt<C>(key: &[u8], iv: &[u8], data: &[u8]) -> Option<Vec<u8>>
where
    C: aes::cipher::BlockCipher + aes::cipher::KeyInit + aes::cipher::BlockDecryptMut,
    cbc::Decryptor<C>: aes::cipher::KeyIvInit + aes::cipher::BlockDecryptMut,
{
    let mut buffer = data.to_vec();
    let decryptor = cbc::Decryptor::<C>::new_from_slices(key, iv).ok()?;
    let len = decryptor
        .decrypt_padded_mut::<aes::cipher::block_padding::NoPadding>(&mut buffer)
        .ok()?
        .len();
    buffer.truncate(len);
    Some(buffer)
}

fn pbkdf2(
    password: &[u8],
    salt: &[u8],
    iterations: u32,
    key_size_bits: usize,
    algorithm: &str,
) -> Option<Vec<u8>> {
    if iterations == 0 || key_size_bits == 0 || !key_size_bits.is_multiple_of(8) {
        return None;
    }
    let hash_len = match normalize_hash(algorithm).as_str() {
        "MD5" => 16,
        "SHA1" => 20,
        "SHA256" => 32,
        "SHA384" => 48,
        "SHA512" => 64,
        _ => return None,
    };
    let dk_len = key_size_bits / 8;
    let blocks = dk_len.div_ceil(hash_len);
    let mut dk = vec![0u8; dk_len];
    for index in 1..=blocks {
        let mut block_salt = salt.to_vec();
        block_salt.extend_from_slice(&(index as u32).to_be_bytes());
        let mut u = hmac_digest(algorithm, password, &block_salt)?;
        let mut t = u.clone();
        for _ in 1..iterations {
            u = hmac_digest(algorithm, password, &u)?;
            for (left, right) in t.iter_mut().zip(u.iter()) {
                *left ^= *right;
            }
        }
        let offset = (index - 1) * hash_len;
        let take = hash_len.min(dk_len - offset);
        dk[offset..offset + take].copy_from_slice(&t[..take]);
    }
    Some(dk)
}

fn pkcs7_pad(data: &[u8]) -> Vec<u8> {
    let pad = 16 - (data.len() % 16);
    let mut out = data.to_vec();
    out.extend(std::iter::repeat_n(pad as u8, pad));
    out
}

fn pkcs7_unpad(data: &[u8]) -> Option<Vec<u8>> {
    let pad = *data.last()? as usize;
    if pad == 0 || pad > 16 || pad > data.len() {
        return None;
    }
    if !data[data.len() - pad..].iter().all(|byte| *byte as usize == pad) {
        return None;
    }
    Some(data[..data.len() - pad].to_vec())
}

fn aes_encrypt(mode: &str, key: &[u8], iv: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let upper = mode.to_uppercase();
    let no_padding = upper.contains("NOPADDING");
    if upper.contains("GCM") {
        let nonce = <[u8; 12]>::try_from(iv).ok()?;
        return match key.len() {
            16 => {
                let cipher = Aes128Gcm::new_from_slice(key).ok()?;
                cipher.encrypt(Nonce::from_slice(&nonce), data).ok()
            }
            32 => {
                let cipher = Aes256Gcm::new_from_slice(key).ok()?;
                cipher.encrypt(Nonce::from_slice(&nonce), data).ok()
            }
            _ => None,
        };
    }
    let data = if no_padding {
        if !data.len().is_multiple_of(16) {
            return None;
        }
        data.to_vec()
    } else {
        pkcs7_pad(data)
    };
    if upper.contains("ECB") {
        return aes_ecb_encrypt(key, &data);
    }
    match key.len() {
        16 => cbc_encrypt::<Aes128>(key, iv, &data),
        24 => cbc_encrypt::<Aes192>(key, iv, &data),
        32 => cbc_encrypt::<Aes256>(key, iv, &data),
        _ => None,
    }
}

fn aes_decrypt(mode: &str, key: &[u8], iv: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let upper = mode.to_uppercase();
    let no_padding = upper.contains("NOPADDING");
    if upper.contains("GCM") {
        let nonce = <[u8; 12]>::try_from(iv).ok()?;
        let plain = match key.len() {
            16 => Aes128Gcm::new_from_slice(key)
                .ok()?
                .decrypt(Nonce::from_slice(&nonce), data)
                .ok()?,
            32 => Aes256Gcm::new_from_slice(key)
                .ok()?
                .decrypt(Nonce::from_slice(&nonce), data)
                .ok()?,
            _ => return None,
        };
        return Some(plain);
    }
    if !data.len().is_multiple_of(16) {
        return None;
    }
    let decoded = if upper.contains("ECB") {
        aes_ecb_decrypt(key, data)?
    } else {
        match key.len() {
            16 => cbc_decrypt::<Aes128>(key, iv, data)?,
            24 => cbc_decrypt::<Aes192>(key, iv, data)?,
            32 => cbc_decrypt::<Aes256>(key, iv, data)?,
            _ => return None,
        }
    };
    if no_padding {
        Some(decoded)
    } else {
        pkcs7_unpad(&decoded)
    }
}

fn sign_data(algorithm: &str, private_key: &[u8], data: &[u8]) -> Result<Vec<u8>, String> {
    match algorithm.to_uppercase().as_str() {
        "RSASSA-PKCS1-V1_5-SHA256" | "RSASSA-PKCS1-V1_5" => sign_rsa(private_key, data),
        "ECDSA-SHA256" | "ECDSA" => sign_ecdsa(private_key, data),
        // Upstream falls back to SHA256withRSA for unknown names.
        _ => sign_rsa(private_key, data),
    }
}

fn sign_rsa(private_key: &[u8], data: &[u8]) -> Result<Vec<u8>, String> {
    use rsa::PrivateKey;
    use rsa::pkcs1v15::SigningKey;
    use rsa::pkcs8::DecodePrivateKey;
    use rsa::signature::{SignatureEncoding, Signer};
    let key = PrivateKey::from_pkcs8_der(private_key).map_err(|_| "Invalid RSA private key".to_owned())?;
    let signing_key = SigningKey::<Sha256>::new(key);
    let signature = signing_key.sign(data);
    Ok(signature.to_vec())
}

/// `SHA256withECDSA` on P-256, P-384 and P-521: the prehash is the plain 32-byte SHA-256 digest.
/// `ecdsa` takes its leftmost bits up to the order size (FIPS 186-4 / SEC 1), which for a digest
/// shorter than the order is the digest itself, as Java and OpenSSL do. Padding it to the field
/// size would shift it on P-521 (521 bits in 66 bytes).
fn sign_ecdsa(private_key: &[u8], data: &[u8]) -> Result<Vec<u8>, String> {
    use p256::ecdsa::signature::hazmat::PrehashSigner as _;
    use p256::pkcs8::DecodePrivateKey as _;
    if let Ok(secret) = p256::SecretKey::from_pkcs8_der(private_key) {
        let digest = Sha256::digest(data);
        let signing_key = p256::ecdsa::SigningKey::from(&secret);
        let signature: p256::ecdsa::Signature = signing_key
            .sign_prehash(&digest)
            .map_err(|_| "ECDSA signing failed".to_owned())?;
        return Ok(signature.to_der().as_bytes().to_vec());
    }
    if let Ok(secret) = p384::SecretKey::from_pkcs8_der(private_key) {
        let digest = Sha256::digest(data);
        let signing_key = p384::ecdsa::SigningKey::from(&secret);
        let signature: p384::ecdsa::Signature = signing_key
            .sign_prehash(&digest)
            .map_err(|_| "ECDSA signing failed".to_owned())?;
        return Ok(signature.to_der().as_bytes().to_vec());
    }
    if let Ok(secret) = p521::SecretKey::from_pkcs8_der(private_key) {
        let digest = Sha256::digest(data);
        let signing_key = p521::ecdsa::SigningKey::from_slice(&secret.to_bytes())
            .map_err(|_| "Invalid EC private key".to_owned())?;
        let signature: p521::ecdsa::Signature = signing_key
            .sign_prehash(&digest)
            .map_err(|_| "ECDSA signing failed".to_owned())?;
        return Ok(signature.to_der().as_bytes().to_vec());
    }
    Err("Invalid EC private key".to_owned())
}

fn verify_signature(
    algorithm: &str,
    public_key: &[u8],
    signature: &[u8],
    data: &[u8],
) -> Result<bool, String> {
    match algorithm.to_uppercase().as_str() {
        "RSASSA-PKCS1-V1_5-SHA256" | "RSASSA-PKCS1-V1_5" => verify_rsa(public_key, signature, data),
        "ECDSA-SHA256" | "ECDSA" => verify_ecdsa(public_key, signature, data),
        _ => verify_rsa(public_key, signature, data),
    }
}

fn verify_rsa(public_key: &[u8], signature: &[u8], data: &[u8]) -> Result<bool, String> {
    use rsa::signature::Verifier;
    let Some(key) = rsa_public_key_from_spki(public_key) else {
        return Err("Invalid RSA public key".to_owned());
    };
    let verifying_key = rsa::pkcs1v15::VerifyingKey::<Sha256>::new(key);
    let Ok(signature) = rsa::pkcs1v15::Signature::try_from(signature) else {
        return Err("Invalid RSA signature".to_owned());
    };
    Ok(verifying_key.verify(data, &signature).is_ok())
}

/// Smallest RSA modulus Java's `KeyFactory.getInstance("RSA")` accepts (`RSAKeyFactory.MIN_MODLEN`).
const RSA_MIN_PUBLIC_KEY_BITS: usize = 512;

/// Decodes an X.509 `SubjectPublicKeyInfo` RSA key like `KeyFactory("RSA").generatePublic`:
/// `rsaEncryption` with NULL parameters and a modulus from 512 bits. `rsa` 0.10's own SPKI
/// decoder starts at 1024 bits, which would refuse keys upstream verifies with.
fn rsa_public_key_from_spki(der: &[u8]) -> Option<rsa::PublicKey> {
    use rsa::pkcs8::der::asn1::Null;
    let spki = rsa::pkcs8::SubjectPublicKeyInfoRef::try_from(der).ok()?;
    if spki.algorithm.oid != rsa::pkcs1::ALGORITHM_OID || spki.algorithm.parameters_any().ok()? != Null.into()
    {
        return None;
    }
    let key = rsa::pkcs1::RsaPublicKeyRef::try_from(spki.subject_public_key.as_bytes()?).ok()?;
    let uint = |bytes: &[u8]| {
        let bits = u32::try_from(bytes.len()).ok()?.checked_mul(8)?;
        rsa::BoxedUint::from_be_slice(bytes, bits).ok()
    };
    let n = uint(key.modulus.as_bytes())?;
    let e = uint(key.public_exponent.as_bytes())?;
    rsa::PublicKey::new_with_size_limits(n, e, RSA_MIN_PUBLIC_KEY_BITS..=rsa::PublicKey::MAX_SIZE).ok()
}

fn verify_ecdsa(public_key: &[u8], signature: &[u8], data: &[u8]) -> Result<bool, String> {
    use p256::ecdsa::signature::hazmat::PrehashVerifier as _;
    use p256::pkcs8::DecodePublicKey as _;
    if let Ok(public) = p256::PublicKey::from_public_key_der(public_key) {
        let digest = Sha256::digest(data);
        let verifying_key = p256::ecdsa::VerifyingKey::from(&public);
        let Ok(signature) = p256::ecdsa::Signature::from_der(signature) else {
            return Err("Invalid ECDSA signature".to_owned());
        };
        return Ok(verifying_key.verify_prehash(&digest, &signature).is_ok());
    }
    if let Ok(public) = p384::PublicKey::from_public_key_der(public_key) {
        let digest = Sha256::digest(data);
        let verifying_key = p384::ecdsa::VerifyingKey::from(&public);
        let Ok(signature) = p384::ecdsa::Signature::from_der(signature) else {
            return Err("Invalid ECDSA signature".to_owned());
        };
        return Ok(verifying_key.verify_prehash(&digest, &signature).is_ok());
    }
    if let Ok(public) = p521::PublicKey::from_public_key_der(public_key) {
        let digest = Sha256::digest(data);
        let verifying_key = p521::ecdsa::VerifyingKey::from(&public);
        let Ok(signature) = p521::ecdsa::Signature::from_der(signature) else {
            return Err("Invalid ECDSA signature".to_owned());
        };
        return Ok(verifying_key.verify_prehash(&digest, &signature).is_ok());
    }
    Err("Invalid EC public key".to_owned())
}

macro_rules! ecb {
    ($cipher:ty, $key:expr, $data:expr, $encrypt:expr) => {{
        let cipher = <$cipher>::new_from_slice($key).ok()?;
        let mut out = Vec::with_capacity($data.len());
        for block in $data.chunks_exact(16) {
            let mut array = [0u8; 16];
            array.copy_from_slice(block);
            if $encrypt {
                let mut block = aes::Block::from(array);
                cipher.encrypt_block(&mut block);
                out.extend_from_slice(block.as_slice());
            } else {
                let mut block = aes::Block::from(array);
                cipher.decrypt_block(&mut block);
                out.extend_from_slice(block.as_slice());
            }
        }
        Some(out)
    }};
}

fn aes_ecb_encrypt(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    use aes::cipher::BlockDecrypt;
    match key.len() {
        16 => ecb!(Aes128, key, data, true),
        24 => ecb!(Aes192, key, data, true),
        32 => ecb!(Aes256, key, data, true),
        _ => None,
    }
}

fn aes_ecb_decrypt(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    match key.len() {
        16 => ecb!(Aes128, key, data, false),
        24 => ecb!(Aes192, key, data, false),
        32 => ecb!(Aes256, key, data, false),
        _ => None,
    }
}

/// `JsonPrimitive.contentOrNull`: a plugin may give a header or a quality as a number.
fn primitive_content(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        serde_json::Value::Bool(flag) => Some(flag.to_string()),
        serde_json::Value::Null | serde_json::Value::Array(_) | serde_json::Value::Object(_) => None,
    }
}

fn result_headers(value: Option<&serde_json::Value>) -> Option<std::collections::BTreeMap<String, String>> {
    let headers: std::collections::BTreeMap<String, String> = value?
        .as_object()?
        .iter()
        .filter_map(|(key, value)| Some((key.clone(), primitive_content(value)?)))
        .collect();
    (!headers.is_empty()).then_some(headers)
}

fn parse_json_results(raw_json: &str) -> Vec<PluginRuntimeResult> {
    let response: Option<Vec<serde_json::Value>> = serde_json::from_str(raw_json).ok();
    let Some(items) = response else {
        return Vec::new();
    };
    let mut results = Vec::new();
    for item in items {
        let Some(object) = item.as_object() else {
            continue;
        };
        let url = match object.get("url") {
            Some(serde_json::Value::String(value)) if !value.trim().is_empty() => value.clone(),
            Some(serde_json::Value::Object(url_object)) => {
                match url_object.get("url").and_then(|value| value.as_str()) {
                    Some(value) if !value.trim().is_empty() => value.to_owned(),
                    _ => continue,
                }
            }
            _ => continue,
        };
        let string_or_null = |key: &str| -> Option<String> {
            object
                .get(key)
                .and_then(primitive_content)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty() && !value.contains("[object"))
        };
        let headers = result_headers(object.get("headers"));
        let subtitles = object
            .get("subtitles")
            .and_then(|value| value.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|entry| {
                        let entry = entry.as_object()?;
                        let url = entry.get("url")?.as_str()?.to_owned();
                        let language = entry
                            .get("language")
                            .and_then(|value| value.as_str())
                            .unwrap_or("Unknown")
                            .to_owned();
                        let name = entry
                            .get("name")
                            .and_then(|value| value.as_str())
                            .map(str::to_owned);
                        let headers = result_headers(entry.get("headers"));
                        Some(PluginSubtitleResult {
                            url,
                            language,
                            name,
                            headers,
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|items| !items.is_empty());
        let clear_keys = nuvio_core::streams::normalize_stream_clear_keys_value(
            object
                .get("behaviorHints")
                .and_then(|value| value.get("clearKeys")),
        );
        results.push(PluginRuntimeResult {
            title: string_or_null("title")
                .or_else(|| string_or_null("name"))
                .unwrap_or_else(|| "Unknown".into()),
            name: string_or_null("name"),
            url,
            quality: string_or_null("quality"),
            size: string_or_null("size"),
            language: string_or_null("language"),
            provider: string_or_null("provider"),
            kind: string_or_null("type"),
            seeders: object
                .get("seeders")
                .and_then(primitive_content)
                .and_then(|value| value.parse().ok()),
            peers: object
                .get("peers")
                .and_then(primitive_content)
                .and_then(|value| value.parse().ok()),
            info_hash: string_or_null("infoHash"),
            headers,
            subtitles,
            clear_keys,
        });
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn desktop_runtime_executes_scraper_code() {
        let results = execute_plugin(
            r#"
            module.exports.getStreams = async function(tmdbId, mediaType) {
                return [{
                    title: "Desktop stream " + tmdbId + " " + mediaType,
                    url: "https://example.test/movie.mp4",
                    quality: "1080p",
                    provider: "Desktop Test"
                }];
            };
            "#
            .into(),
            "603".into(),
            "movie".into(),
            None,
            None,
            "desktop-runtime-test".into(),
            None,
            None,
        )
        .await;
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Desktop stream 603 movie");
        assert_eq!(results[0].url, "https://example.test/movie.mp4");
        assert_eq!(results[0].quality.as_deref(), Some("1080p"));
        assert_eq!(results[0].provider.as_deref(), Some("Desktop Test"));
    }

    #[tokio::test]
    async fn desktop_runtime_handles_concurrent_scraper_executions() {
        let mut tasks = Vec::new();
        for index in 0..32 {
            tasks.push(tokio::spawn(execute_plugin(
                r#"
                module.exports.getStreams = async function(tmdbId, mediaType) {
                    await Promise.resolve();
                    return [{
                        title: "Concurrent stream " + tmdbId + " " + mediaType,
                        url: "https://example.test/" + tmdbId + ".mp4",
                        provider: "Desktop Stress Test"
                    }];
                };
                "#
                .into(),
                index.to_string(),
                "movie".into(),
                None,
                None,
                format!("desktop-runtime-stress-{index}"),
                None,
                None,
            )));
        }
        for (index, task) in tasks.into_iter().enumerate() {
            let streams = task.await.unwrap();
            assert_eq!(streams.len(), 1);
            assert_eq!(streams[0].url, format!("https://example.test/{index}.mp4"));
        }
    }

    #[tokio::test]
    async fn runtime_reports_errors_as_empty_and_exposes_settings_layout() {
        let failed = execute_plugin(
            "module.exports.getStreams = async function() { throw new Error('boom'); };".into(),
            "1".into(),
            "movie".into(),
            None,
            None,
            "runtime-error-test".into(),
            None,
            None,
        )
        .await;
        assert!(failed.is_empty());
        let layout = get_plugin_settings_layout(
            r#"
            module.exports.onSettings = async function() {
                return [{ type: "input", key: "api", title: "API key" }];
            };
            "#
            .into(),
            "settings-test".into(),
            None,
        )
        .await;
        assert_eq!(
            layout.as_deref(),
            Some(r#"[{"type":"input","key":"api","title":"API key"}]"#)
        );
    }

    #[tokio::test]
    async fn runtime_native_fetch_uses_loopback_and_crypto_basics_match() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer).await;
                let body = "synthetic-body";
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        });
        let code = format!(
            r#"
            module.exports.getStreams = async function() {{
                var response = await fetch("http://{address}/stream");
                var text = await response.text();
                var parsed = new URL("https://example.test:8443/a/b?q=1#h");
                if (text !== "synthetic-body" || parsed.hostname !== "example.test" || parsed.port !== "8443") {{
                    return [];
                }}
                var digestHex = __crypto_digest_hex_raw("SHA256", "616263");
                var hmacHex = __crypto_hmac_hex_raw("SHA256", "6b6579", "746865206d657373616765");
                return [{{
                    title: digestHex + ":" + hmacHex,
                    url: "https://example.test/ok.mp4",
                    behaviorHints: {{ clearKeys: {{ "00112233445566778899aabbccddeeff": "ffeeddccbbaa99887766554433221100" }} }}
                }}];
            }};
            "#
        );
        let results = execute_plugin(
            code,
            "1".into(),
            "movie".into(),
            None,
            None,
            "fetch-test".into(),
            None,
            None,
        )
        .await;
        assert_eq!(results.len(), 1);
        assert_eq!(
            results[0].title,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad:a562bc61d1c9dd0f0751c9017482806dc6d50b033a1692c7507b10a0f1e4c4ef"
        );
        assert!(results[0].clear_keys.is_some());
    }

    /// A loopback server that answers every request with `body<path>` after `delay`, any number
    /// at once; `None` never answers.
    async fn delayed_server(delay: Option<Duration>) -> std::net::SocketAddr {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buffer = [0u8; 4096];
                    let read = stream.read(&mut buffer).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
                    let path = request.split_whitespace().nth(1).unwrap_or("/").to_owned();
                    let Some(delay) = delay else {
                        tokio::time::sleep(Duration::from_secs(120)).await;
                        return;
                    };
                    tokio::time::sleep(delay).await;
                    let body = format!("body{path}");
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        address
    }

    async fn run(code: String, id: &str) -> (Vec<PluginRuntimeResult>, Duration) {
        let started = Instant::now();
        let results = execute_plugin(
            code,
            "603".into(),
            "movie".into(),
            None,
            None,
            id.into(),
            None,
            None,
        )
        .await;
        (results, started.elapsed())
    }

    /// TST-17: the fetches a plugin starts together run together, as `__native_fetch` is an
    /// `asyncFunction` upstream. A blocking host fetch ran them one after another (4 x 400 ms).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn fetches_a_plugin_starts_together_run_together() {
        let address = delayed_server(Some(Duration::from_millis(400))).await;
        let code = format!(
            r#"
            module.exports.getStreams = async function() {{
                var bodies = await Promise.all([1, 2, 3, 4].map(function(index) {{
                    return fetch("http://{address}/" + index).then(function(response) {{ return response.text(); }});
                }}));
                return [{{ title: bodies.join(","), url: "https://example.test/a.mp4" }}];
            }};
            "#
        );
        let (results, elapsed) = run(code, "parallel-fetch-test").await;
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "body/1,body/2,body/3,body/4");
        assert!(elapsed < Duration::from_millis(1_200), "{elapsed:?}");
    }

    /// TST-17: a timer never blocks the script. A blocking `__plugin_sleep` made the usual
    /// fetch guard (`setTimeout(abort, 5000)` cleared after the answer) and a race against a
    /// timeout cost their full 5 s each, and fired timers in the order they were set.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn plugin_timers_never_block_the_script() {
        let address = delayed_server(Some(Duration::from_millis(100))).await;
        let code = format!(
            r#"
            module.exports.getStreams = async function() {{
                var guard = setTimeout(function() {{}}, 5000);
                var first = await (await fetch("http://{address}/a")).text();
                clearTimeout(guard);
                var raced = await Promise.race([
                    fetch("http://{address}/b").then(function(response) {{ return response.text(); }}),
                    new Promise(function(resolve) {{ setTimeout(function() {{ resolve("timeout"); }}, 5000); }})
                ]);
                var order = [];
                await new Promise(function(done) {{
                    setTimeout(function() {{ order.push("late"); done(); }}, 120);
                    setTimeout(function() {{ order.push("early"); }}, 60);
                }});
                // `FetchBridge.kt`: a missing argument takes its default (GET, no body).
                var direct = JSON.parse(await __native_fetch("http://{address}/c")).body;
                return [{{ title: [first, raced, order.join(","), direct].join("|"), url: "https://example.test/a.mp4" }}];
            }};
            "#
        );
        let (results, elapsed) = run(code, "timer-test").await;
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "body/a|body/b|early,late|body/c");
        assert!(elapsed < Duration::from_millis(2_500), "{elapsed:?}");
    }

    /// TST-17: plugins run side by side (`MAX_CONCURRENT_PLUGINS` at once): six plugins that each
    /// wait 700 ms take about 700 ms, not their sum.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn plugins_run_side_by_side() {
        let started = Instant::now();
        let tasks: Vec<_> = (0..6)
            .map(|index| {
                tokio::spawn(run(
                    format!(
                        r#"
                        module.exports.getStreams = async function() {{
                            await new Promise(function(resolve) {{ setTimeout(resolve, 700); }});
                            return [{{ title: "plugin {index}", url: "https://example.test/{index}.mp4" }}];
                        }};
                        "#
                    ),
                    "side-by-side-test",
                ))
            })
            .collect();
        for task in tasks {
            assert_eq!(task.await.unwrap().0.len(), 1);
        }
        let elapsed = started.elapsed();
        assert!(elapsed < Duration::from_millis(2_000), "{elapsed:?}");
    }

    /// Every plugin ends: at its deadline with timers or a fetch still pending, and at once when
    /// it waits on a promise nothing can settle.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_plugin_always_ends_by_its_deadline() {
        let silent = delayed_server(None).await;
        for code in [
            "module.exports.getStreams = function() { setInterval(function() {}, 50); return new Promise(function() {}); };".to_owned(),
            format!(
                "module.exports.getStreams = async function() {{ await fetch('http://{silent}/never'); return [{{ title: 'x', url: 'https://example.test/x.mp4' }}]; }};"
            ),
        ] {
            let started = Instant::now();
            let deadline = started + Duration::from_millis(400);
            let outcome = tokio::task::spawn_blocking(move || {
                run_plugin_until(&code, "deadline-test", "{}", "{}", "", CallKind::Execute, deadline)
            })
            .await
            .unwrap();
            let elapsed = started.elapsed();
            assert_eq!(outcome, Ok(None));
            assert!(elapsed >= Duration::from_millis(350) && elapsed < Duration::from_millis(1_500), "{elapsed:?}");
        }
        let started = Instant::now();
        let outcome = tokio::task::spawn_blocking(|| {
            run_plugin_until(
                "module.exports.getStreams = function() { return new Promise(function() {}); };",
                "idle-test",
                "{}",
                "{}",
                "",
                CallKind::Execute,
                Instant::now() + Duration::from_secs(30),
            )
        })
        .await
        .unwrap();
        assert_eq!(outcome, Ok(None));
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn plugin_sleep_clamps_to_timer_limit_and_deadline() {
        assert_eq!(clamped_plugin_sleep_ms(120_000.0, u64::MAX), 60_000);
        assert_eq!(clamped_plugin_sleep_ms(60_000.0, 60_000), 60_000);
        assert_eq!(clamped_plugin_sleep_ms(500.0, 100), 100);
        assert_eq!(clamped_plugin_sleep_ms(-5.0, 100), 0);
        assert_eq!(clamped_plugin_sleep_ms(f64::NAN, 100), 0);
        assert_eq!(clamped_plugin_sleep_ms(100.0, 0), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn native_fetch_matches_okhttp_request_and_response_semantics() {
        use std::sync::Mutex as StdMutex;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let captured = Arc::new(StdMutex::new(Vec::<u8>::new()));
        let captured_server = Arc::clone(&captured);
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 4096];
            loop {
                let read = stream.read(&mut buffer).await.unwrap_or(0);
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
                if let Some(index) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                    let header_end = index + 4;
                    let head = String::from_utf8_lossy(&request[..header_end]).to_lowercase();
                    let content_length = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|value| value.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    while request.len() < header_end + content_length {
                        let read = stream.read(&mut buffer).await.unwrap_or(0);
                        if read == 0 {
                            break;
                        }
                        request.extend_from_slice(&buffer[..read]);
                    }
                    break;
                }
            }
            *captured_server.lock().unwrap() = request;
            let body = b"\xe9abc";
            let mut response = Vec::new();
            response.extend_from_slice(
                b"HTTP/1.1 201 Created By Test\r\nX-Multi: a\r\nX-Multi: b\r\nContent-Type: text/plain; charset=iso-8859-1\r\nConnection: close\r\nContent-Length: 4\r\n\r\n",
            );
            response.extend_from_slice(body);
            let _ = stream.write_all(&response).await;
            let _ = stream.shutdown().await;
        });
        let url = format!("http://{address}/path with space?q=a b");
        let headers = r#"{"Accept-Encoding":"br","user-agent":"plugin-agent","X-Empty":"","X-Test":"value"}"#;
        let response = tokio::task::spawn_blocking(move || {
            perform_native_fetch(&url, "  post  ", headers, "text", "hello", true)
        })
        .await
        .unwrap()
        .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&response).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["status"], 201);
        assert_eq!(parsed["statusText"], "Created By Test");
        assert_eq!(parsed["body"], "\u{e9}abc");
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(parsed["bodyBase64"].as_str().unwrap())
                .unwrap(),
            "\u{e9}abc".as_bytes()
        );
        assert_eq!(parsed["headers"]["x-multi"], "a,b");
        assert_eq!(
            parsed["headers"]["content-type"],
            "text/plain; charset=iso-8859-1"
        );
        let request = String::from_utf8_lossy(&captured.lock().unwrap()).to_string();
        let head = request.split("\r\n\r\n").next().unwrap().to_string();
        let lower = head.to_lowercase();
        assert!(head.starts_with("POST /path%20with%20space?q=a%20b "));
        assert!(lower.contains("accept-encoding: gzip"));
        assert!(!lower.contains("accept-encoding: br"));
        assert!(!lower.contains("plugin-agent"));
        assert_eq!(lower.matches("user-agent:").count(), 1);
        assert!(lower.contains(
            "user-agent: mozilla/5.0 (windows nt 10.0; win64; x64) applewebkit/537.36 nuviodesktop/"
        ));
        assert!(lower.contains("content-type: application/x-www-form-urlencoded"));
        assert!(!lower.contains("x-empty"));
        assert!(lower.contains("x-test: value"));
        assert!(request.ends_with("\r\n\r\nhello"));
    }

    /// Answers one request per response, in order, and returns the requests it got.
    fn answering(responses: Vec<String>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            responses
                .into_iter()
                .map(|response| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut request = Vec::new();
                    let mut buffer = [0u8; 4096];
                    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                        let read = stream.read(&mut buffer).unwrap();
                        assert_ne!(read, 0, "the request ended early");
                        request.extend_from_slice(&buffer[..read]);
                    }
                    stream.write_all(response.as_bytes()).unwrap();
                    String::from_utf8_lossy(&request).to_lowercase()
                })
                .collect()
        });
        (base, server)
    }

    fn redirect_to(status: u16, location: &str) -> String {
        format!(
            "HTTP/1.1 {status} Moved\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    }

    // TST-37: a link page that checks the plugin's Referer and session cookie after a redirect to
    // another host. OkHttp sends the request's own headers again; reqwest replaced the Referer by
    // the redirecting page and dropped the Cookie.
    #[test]
    fn a_redirect_keeps_the_plugins_referer_and_cookie() {
        let (files, file_server) = answering(vec![
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".into(),
        ]);
        let (page, page_server) = answering(vec![redirect_to(302, &format!("{files}/link?id=1"))]);
        let response = perform_native_fetch(
            &format!("{page}/page"),
            "GET",
            r#"{"Referer":"https://page.example/","Cookie":"session=1","Authorization":"Basic abc"}"#,
            "none",
            "",
            true,
        )
        .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&response).unwrap();
        assert_eq!(parsed["body"], "ok");
        assert_eq!(parsed["url"], format!("{files}/link?id=1"));
        page_server.join().unwrap();
        let request = &file_server.join().unwrap()[0];
        assert!(
            request.contains("\r\nreferer: https://page.example/\r\n"),
            "{request}"
        );
        assert!(request.contains("\r\ncookie: session=1\r\n"), "{request}");
        assert!(
            !request.contains("authorization:"),
            "another host gets no credentials"
        );
    }

    #[test]
    fn a_redirected_form_becomes_a_get_and_a_manual_redirect_is_not_followed() {
        let (base, server) = answering(vec![
            redirect_to(303, "/result"),
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            redirect_to(302, "/result"),
        ]);
        let headers = r#"{"Content-Type":"application/json"}"#;
        perform_native_fetch(&format!("{base}/form"), "PUT", headers, "text", "{}", true).unwrap();
        let manual = perform_native_fetch(&format!("{base}/form"), "GET", "{}", "none", "", false).unwrap();
        let manual: serde_json::Value = serde_json::from_str(&manual).unwrap();
        assert_eq!(manual["status"], 302);
        assert_eq!(manual["headers"]["location"], "/result");
        let requests = server.join().unwrap();
        assert!(requests[0].starts_with("put /form "));
        assert!(requests[1].starts_with("get /result "), "{}", requests[1]);
        assert!(!requests[1].contains("content-type:"), "{}", requests[1]);
    }

    #[test]
    fn redirects_follow_okhttps_rules() {
        let request = FetchRequest {
            method: "POST".into(),
            url: "https://page.example/a/b".parse().unwrap(),
            headers: vec![
                ("Content-Type".into(), "text/plain".into()),
                ("authorization".into(), "Basic abc".into()),
            ],
            body: Some(b"body".to_vec()),
        };
        let same = request.redirected(307, Some("../c?d=1")).unwrap();
        assert_eq!(same.url.as_str(), "https://page.example/c?d=1");
        assert_eq!(
            (same.method.as_str(), &same.headers, &same.body),
            ("POST", &request.headers, &request.body)
        );
        let get = request.redirected(301, Some("http://page.example/a")).unwrap();
        assert_eq!((get.method.as_str(), get.body), ("GET", None));
        assert!(get.headers.is_empty(), "the scheme changed: {:?}", get.headers);
        for (status, location) in [
            (200, Some("/x")),
            (304, Some("/x")),
            (302, None),
            (302, Some("intent://open")),
        ] {
            assert_eq!(
                request.redirected(status, location),
                None,
                "{status} {location:?}"
            );
        }
    }

    #[test]
    fn a_redirect_loop_ends_like_okhttps() {
        let (base, server) = answering(vec![redirect_to(302, "/again"); MAX_FOLLOW_UPS + 1]);
        let error = perform_native_fetch(&base, "GET", "{}", "none", "", true).unwrap_err();
        assert_eq!(error, "Too many follow-up requests: 21");
        assert_eq!(server.join().unwrap().len(), MAX_FOLLOW_UPS + 1);
    }

    // `value.jsonPrimitive.contentOrNull` (`PluginRuntime.kt:209-213`).
    #[test]
    fn numbers_in_a_result_are_read_as_text() {
        let results = parse_json_results(
            r#"[{"url":"https://files.example/a.mkv","quality":720,"seeders":"12","peers":3,
                "headers":{"X-Count":1,"X-Flag":true,"X-None":null,"Referer":"https://page.example/"}}]"#,
        );
        let result = &results[0];
        assert_eq!(result.quality.as_deref(), Some("720"));
        assert_eq!((result.seeders, result.peers), (Some(12), Some(3)));
        let headers: Vec<(&str, &str)> = result
            .headers
            .as_ref()
            .unwrap()
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        assert_eq!(
            headers,
            [
                ("Referer", "https://page.example/"),
                ("X-Count", "1"),
                ("X-Flag", "true")
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn native_fetch_errors_and_body_header_limits_match() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let invalid = native_fetch("http://127.0.0.1:1/", "POST", "{}", "base64", "not base64!", true);
        let invalid_json: serde_json::Value = serde_json::from_str(&invalid).unwrap();
        assert_eq!(invalid_json["ok"], false);
        assert_eq!(invalid_json["url"], "http://127.0.0.1:1/");
        assert!(invalid.contains("Invalid base64 fetch body"));
        let unknown = native_fetch("http://127.0.0.1:1/", "POST", "{}", "wat", "", true);
        assert!(unknown.contains("Unsupported fetch body kind: wat"));

        // GET never sends a body or default content type.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let captured = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        let captured_server = Arc::clone(&captured);
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0u8; 4096];
            let mut request = Vec::new();
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).await.unwrap_or(0);
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
            }
            *captured_server.lock().unwrap() = request;
            let large_header = "h".repeat(MAX_FETCH_HEADER_VALUE_CHARS + 20);
            let body = vec![b'a'; DEFAULT_RAW_HTTP_RESPONSE_MAX_BYTES + 5];
            let head = format!(
                "HTTP/1.1 200 OK\r\nX-Large: {large_header}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(&body).await;
            let _ = stream.shutdown().await;
        });
        let url = format!("http://{address}/get");
        let response = tokio::task::spawn_blocking(move || {
            perform_native_fetch(
                &url,
                "get",
                r#"{"User-Agent":"plugin-exact"}"#,
                "text",
                "ignored",
                true,
            )
        })
        .await
        .unwrap()
        .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&response).unwrap();
        let parsed_body = parsed["body"].as_str().unwrap();
        assert!(parsed_body.ends_with(FETCH_TRUNCATION_SUFFIX));
        assert_eq!(
            parsed_body.len(),
            DEFAULT_RAW_HTTP_RESPONSE_MAX_BYTES + FETCH_TRUNCATION_SUFFIX.len()
        );
        let encoded = parsed["bodyBase64"].as_str().unwrap();
        assert_eq!(
            base64::engine::general_purpose::STANDARD.decode(encoded).unwrap(),
            parsed_body.as_bytes()
        );
        let large = parsed["headers"]["x-large"].as_str().unwrap();
        assert_eq!(large.encode_utf16().count(), MAX_FETCH_HEADER_VALUE_CHARS);
        assert!(large.ends_with(FETCH_TRUNCATION_SUFFIX));
        let request = String::from_utf8_lossy(&captured.lock().unwrap()).to_string();
        assert!(request.starts_with("GET /get "));
        assert!(!request.to_lowercase().contains("content-type:"));
        assert!(!request.ends_with("ignored"));
        let lower = request.to_lowercase();
        assert!(lower.contains("user-agent: plugin-exact"));
        assert!(!lower.contains("nuvio/"));
    }

    #[tokio::test]
    async fn cheerio_dom_bridge_matches_upstream_host_contract() {
        let results = execute_plugin(
            r#"
            module.exports.getStreams = async function() {
                var cheerio = require('cheerio');
                var $ = cheerio.load('<div id="a"><a class="x" href="/1">First <span>Link</span></a><a class="x" href="/2">Second</a><p data-k="v">Hello <b>World</b></p></div>');
                var links = $('a.x');
                var first = links.first();
                return [{
                    title: [
                        links.length,
                        first.text(),
                        first.attr('href'),
                        first.next().attr('href'),
                        $('p').html(),
                        $('a:contains("Second")').attr('href'),
                        links.eq(1).prev().text(),
                        $('a[href="/2"]').length,
                        $('p').attr('data-k'),
                        $('p').attr('missing') === undefined,
                        links.find('span').text(),
                        cheerio.load('<a href="https://example.test/z">Z</a>')('a').attr('abs:href'),
                        first.attr('abs:href') === undefined
                    ].join('|'),
                    url: "https://example.test/dom.mp4"
                }];
            };
            "#
            .into(),
            "1".into(),
            "movie".into(),
            None,
            None,
            "dom-bridge-test".into(),
            None,
            None,
        )
        .await;
        assert_eq!(results.len(), 1);
        assert_eq!(
            results[0].title,
            "2|First Link|/1|/2|Hello <b>World</b>|/2|First Link|1|v|true|Link|https://example.test/z|true"
        );
    }

    #[tokio::test]
    async fn rsa_ecdsa_sign_verify_and_legacy_crypto_bridges_match() {
        use p256::elliptic_curve::Generate as _;
        use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey};
        let mut rng = p256::elliptic_curve::common::getrandom::SysRng;
        let rsa_private = rsa::PrivateKey::new(&mut rng, 1024).unwrap();
        let rsa_private_der = rsa_private.to_pkcs8_der().unwrap().as_bytes().to_vec();
        let rsa_public_der = rsa_private
            .to_public_key()
            .to_public_key_der()
            .unwrap()
            .as_bytes()
            .to_vec();
        let p256_secret = p256::SecretKey::generate();
        let p256_private_der = p256_secret.to_pkcs8_der().unwrap().as_bytes().to_vec();
        let p256_public_der = p256_secret
            .public_key()
            .to_public_key_der()
            .unwrap()
            .as_bytes()
            .to_vec();
        let p521_secret = p521::SecretKey::generate();
        let p521_private_der = p521_secret.to_pkcs8_der().unwrap().as_bytes().to_vec();
        let p521_public_der = p521_secret
            .public_key()
            .to_public_key_der()
            .unwrap()
            .as_bytes()
            .to_vec();
        for (label, private_der, public_der) in [
            ("rsa", rsa_private_der.as_slice(), rsa_public_der.as_slice()),
            ("p256", p256_private_der.as_slice(), p256_public_der.as_slice()),
            ("p521", p521_private_der.as_slice(), p521_public_der.as_slice()),
        ] {
            let algorithm = if label == "rsa" {
                "RSASSA-PKCS1-V1_5-SHA256"
            } else {
                "ECDSA-SHA256"
            };
            let signature = sign_data(algorithm, private_der, b"hello")
                .unwrap_or_else(|error| panic!("{label} sign failed: {error}"));
            assert!(
                verify_signature(algorithm, public_der, &signature, b"hello")
                    .unwrap_or_else(|error| panic!("{label} verify error: {error}")),
                "{label} verify failed"
            );
        }
        let code = format!(
            r#"
            module.exports.getStreams = async function() {{
                var data = "68656c6c6f";
                var rsaPriv = "{rsa_priv}";
                var rsaPub = "{rsa_pub}";
                var ecPriv = "{ec_priv}";
                var ecPub = "{ec_pub}";
                var p521Priv = "{p521_priv}";
                var p521Pub = "{p521_pub}";
                var rsaSig = __crypto_sign_hex("RSASSA-PKCS1-V1_5-SHA256", rsaPriv, data);
                var ecSig = __crypto_sign_hex("ECDSA-SHA256", ecPriv, data);
                var p521Sig = __crypto_sign_hex("ECDSA-SHA256", p521Priv, data);
                var signThrew = false;
                try {{
                    __crypto_sign_hex("RSASSA-PKCS1-V1_5-SHA256", "00", data);
                }} catch (e) {{
                    signThrew = e instanceof Error;
                }}
                var verifyKeyThrew = false;
                try {{
                    __crypto_verify_hex("RSASSA-PKCS1-V1_5-SHA256", "00", "00", data);
                }} catch (e) {{
                    verifyKeyThrew = e instanceof Error;
                }}
                var verifySigThrew = false;
                try {{
                    __crypto_verify_hex("ECDSA-SHA256", ecPub, "00", data);
                }} catch (e) {{
                    verifySigThrew = e instanceof Error;
                }}
                return [{{
                    title: [
                        __crypto_verify_hex("RSASSA-PKCS1-V1_5-SHA256", rsaPub, rsaSig, data),
                        __crypto_verify_hex("ECDSA-SHA256", ecPub, ecSig, data),
                        __crypto_verify_hex("ECDSA-SHA256", p521Pub, p521Sig, data),
                        __crypto_verify_hex("ECDSA-SHA256", ecPub, ecSig, "00"),
                        signThrew,
                        verifyKeyThrew,
                        verifySigThrew,
                        __crypto_base64_encode("hello"),
                        __crypto_base64_decode("aGVsbG8="),
                        __crypto_utf8_to_hex("abc"),
                        __crypto_hex_to_utf8("616263"),
                        __crypto_digest_hex("SHA256", "abc")
                    ].join("|"),
                    url: "https://example.test/crypto.mp4"
                }}];
            }};
            "#,
            rsa_priv = hex_encode(&rsa_private_der),
            rsa_pub = hex_encode(&rsa_public_der),
            ec_priv = hex_encode(&p256_private_der),
            ec_pub = hex_encode(&p256_public_der),
            p521_priv = hex_encode(&p521_private_der),
            p521_pub = hex_encode(&p521_public_der),
        );
        let results = execute_plugin(
            code,
            "1".into(),
            "movie".into(),
            None,
            None,
            "crypto-sign-test".into(),
            None,
            None,
        )
        .await;
        assert_eq!(results.len(), 1);
        assert_eq!(
            results[0].title,
            "true|true|true|false|true|true|true|aGVsbG8=|hello|616263|abc|ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    /// OpenSSL interop of `__crypto_sign` / `__crypto_verify` (`SHA256withRSA` and
    /// `SHA256withECDSA` upstream) for RSA 512 to 4096 bits, e=3, and ECDSA on P-256, P-384 and
    /// P-521 (R11-04, R11-05). Keys and signatures were written by OpenSSL
    /// (`testdata/plugin-crypto-interop.txt`, test keys only, made and re-checked with
    /// `tools/plugin-crypto-fixtures.py`), so this test needs no OpenSSL.
    #[test]
    fn plugin_signatures_interoperate_with_openssl() {
        let fixture: std::collections::HashMap<&str, Vec<u8>> =
            include_str!("../testdata/plugin-crypto-interop.txt")
                .lines()
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .filter_map(|line| line.split_once('='))
                .map(|(key, value)| (key, hex_decode(value)))
                .collect();
        let value = |key: String| {
            fixture
                .get(key.as_str())
                .unwrap_or_else(|| panic!("fixture has no {key}"))
                .clone()
        };
        let message = value("message".to_owned());
        let mut tampered = message.clone();
        tampered[0] ^= 1;
        let mut failures = Vec::new();
        for name in [
            "rsa512",
            "rsa1024",
            "rsa2048",
            "rsa4096",
            "rsa3072e3",
            "p256",
            "p384",
            "p521",
        ] {
            let rsa = name.starts_with("rsa");
            let algorithm = if rsa {
                "RSASSA-PKCS1-V1_5-SHA256"
            } else {
                "ECDSA-SHA256"
            };
            let private = value(format!("{name}.private"));
            let public = value(format!("{name}.public"));
            let theirs = value(format!("{name}.openssl_signature"));

            // OpenSSL signs, the bridge verifies.
            let verified = verify_signature(algorithm, &public, &theirs, &message);
            if verified != Ok(true) {
                failures.push(format!(
                    "{name}: OpenSSL's signature does not verify: {verified:?}"
                ));
            }
            let verified = verify_signature(algorithm, &public, &theirs, &tampered);
            if verified != Ok(false) {
                failures.push(format!("{name}: a changed message verifies: {verified:?}"));
            }

            // The bridge signs, OpenSSL verifies. PKCS#1 v1.5 and RFC 6979 ECDSA are deterministic:
            // the bridge must give OpenSSL's own RSA signature and the ECDSA signature OpenSSL
            // accepted when the fixtures were written.
            let expected = if rsa {
                Some(theirs.clone())
            } else {
                fixture.get(format!("{name}.bridge_signature").as_str()).cloned()
            };
            match sign_data(algorithm, &private, &message) {
                Ok(ours) if Some(&ours) == expected.as_ref() => {}
                Ok(ours) => failures.push(format!(
                    "{name}: the bridge signs differently; if this is a valid new value, check it \
                     with OpenSSL first:\n{name}.bridge_signature={}",
                    hex_encode(&ours)
                )),
                Err(error) => failures.push(format!("{name}: the bridge cannot sign: {error}")),
            }
        }
        assert!(
            failures.is_empty(),
            "OpenSSL interop differences:\n{}",
            failures.join("\n")
        );
    }
}
