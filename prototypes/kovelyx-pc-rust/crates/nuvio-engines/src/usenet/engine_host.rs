//! `UsenetEngineHost.desktop.kt`: the engine executable this build ships and the child process
//! that runs it, as Android does.
//!
//! The engine reads one bootstrap record from stdin, answers one readiness record on stdout,
//! `{"protocol":1,"port":N}`, and serves its loopback HTTP API until stdin closes. stdin stays
//! open until [`UsenetEngineHost::stop`]: when the app exits, even abruptly, the pipe closes and
//! the engine stops on its own.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::error::{PreparationScope, UsenetPreparationError};

/// Why [`UsenetEngineHost::start`] failed: a classified failure the sidecar passes on, or anything
/// else, which it reports as "The Usenet engine could not start." (`UsenetSidecar.start`).
#[derive(Debug)]
pub enum EngineStartError {
    Preparation(UsenetPreparationError),
    Other(String),
}

impl std::fmt::Display for EngineStartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Preparation(error) => write!(f, "{error}"),
            Self::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for EngineStartError {}

/// `UsenetEngineHost`: runs the engine for the sidecar. Either way the engine serves its loopback
/// HTTP API.
pub trait UsenetEngineHost: Send + Sync {
    /// Where the engine keeps downloaded NZBs.
    fn nzb_cache_dir(&self) -> String;

    /// PEM certificates the engine is to trust; empty when it reads the system's itself.
    fn certificates(&self) -> Vec<String>;

    /// Starts the engine with `bootstrap`, the record it reads at startup, and returns its
    /// readiness record, `{"protocol":1,"port":N}`. `mark` names startup steps. Blocks the calling
    /// thread.
    fn start(&self, bootstrap: &str, mark: &mut dyn FnMut(&str)) -> Result<String, EngineStartError>;

    fn is_running(&self) -> bool;

    /// Stops the engine; its sessions and sockets go with it.
    fn stop(&self);

    fn clear_nzb_cache(&self);
}

/// `NZB_CACHE_DIR` of `UsenetSidecar`, under the app's cache directory.
pub const NZB_CACHE_DIR: &str = "usenet-nzb";

/// The engine's file name on this computer.
pub const fn engine_file_name() -> &'static str {
    if cfg!(windows) {
        "nuvio-usenet.exe"
    } else {
        "nuvio-usenet"
    }
}

/// `DesktopUsenetEngineBinary.isAvailable`: whether an engine is built for this computer —
/// Windows and Linux on x64, and macOS.
pub const fn engine_available() -> bool {
    cfg!(target_os = "macos")
        || ((cfg!(windows) || cfg!(target_os = "linux")) && cfg!(target_arch = "x86_64"))
}

/// `DesktopUsenetEngineBinary.resolve`: the executable to start; `None` when this build has none.
///
/// `override_path` is the developer override (upstream's `-Dnuvio.usenet.engine=/path`): when it
/// is set, only that file counts. Otherwise the first existing file of `candidates` (the bundle's
/// copy, then the build's own download) is used.
pub fn resolve_engine_binary(override_path: Option<&Path>, candidates: &[PathBuf]) -> Option<PathBuf> {
    if !engine_available() {
        return None;
    }
    if let Some(path) = override_path.filter(|path| !path.as_os_str().is_empty()) {
        return path.is_file().then(|| path.to_path_buf());
    }
    candidates.iter().find(|path| path.is_file()).cloned()
}

/// `File.canExecute`.
fn can_execute(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

struct RunningEngine {
    child: Child,
    /// Kept open until stop: closing it stops the engine.
    stdin: Option<ChildStdin>,
}

/// `DesktopUsenetEngineHost`: runs the engine as a child process.
pub struct ProcessEngineHost {
    binary: Box<dyn Fn() -> Option<PathBuf> + Send + Sync>,
    cache_dir: PathBuf,
    ready_timeout: Duration,
    process: Mutex<Option<RunningEngine>>,
}

impl ProcessEngineHost {
    /// How long the engine has to answer its readiness record (`ready.get(15, TimeUnit.SECONDS)`).
    pub const READY_TIMEOUT: Duration = Duration::from_secs(15);
    /// How long stop waits for the engine to exit after stdin closes (`waitFor(2, SECONDS)`).
    const STOP_WAIT: Duration = Duration::from_secs(2);

    /// `binary` resolves the executable at each start; `cache_dir` is the app's cache directory.
    pub fn new(binary: impl Fn() -> Option<PathBuf> + Send + Sync + 'static, cache_dir: PathBuf) -> Self {
        Self::with_ready_timeout(binary, cache_dir, Self::READY_TIMEOUT)
    }

    pub fn with_ready_timeout(
        binary: impl Fn() -> Option<PathBuf> + Send + Sync + 'static,
        cache_dir: PathBuf,
        ready_timeout: Duration,
    ) -> Self {
        Self {
            binary: Box::new(binary),
            cache_dir,
            ready_timeout,
            process: Mutex::new(None),
        }
    }

    fn process(&self) -> std::sync::MutexGuard<'_, Option<RunningEngine>> {
        self.process
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Reads the engine's stderr until it ends, keeping none of it: no credentials in the app's logs.
/// Stopping the engine closes the stream under this read, which then ends.
fn drain_quietly(mut input: impl Read) {
    let mut bytes = [0u8; 4096];
    while matches!(input.read(&mut bytes), Ok(read) if read > 0) {
        // Discarded.
    }
}

impl UsenetEngineHost for ProcessEngineHost {
    fn nzb_cache_dir(&self) -> String {
        self.cache_dir.join(NZB_CACHE_DIR).to_string_lossy().into_owned()
    }

    // The engine reads the system's trust store itself on Windows, macOS and Linux.
    fn certificates(&self) -> Vec<String> {
        Vec::new()
    }

    fn start(&self, bootstrap: &str, mark: &mut dyn FnMut(&str)) -> Result<String, EngineStartError> {
        let binary = (self.binary)().filter(|path| can_execute(path));
        let Some(binary) = binary else {
            return Err(EngineStartError::Preparation(UsenetPreparationError::new(
                "The Usenet engine is missing from this build.",
                PreparationScope::Engine,
            )));
        };
        let mut command = Command::new(&binary);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // As the JVM starts children: no console window for the engine.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command
            .spawn()
            .map_err(|error| EngineStartError::Other(error.to_string()))?;
        mark("sidecar_spawned");
        let stderr = child.stderr.take();
        let stdout = child.stdout.take();
        let mut stdin = child.stdin.take();
        if let Some(stderr) = stderr {
            let _ = std::thread::Builder::new()
                .name("usenet-sidecar-io".into())
                .spawn(move || drain_quietly(stderr));
        }
        let written = stdin.as_mut().map(|pipe| {
            pipe.write_all(format!("{bootstrap}\n").as_bytes())
                .and_then(|()| pipe.flush())
        });
        // The process is owned from here on, so a failed start can still be stopped.
        *self.process() = Some(RunningEngine { child, stdin });
        if let Some(Err(error)) = written {
            return Err(EngineStartError::Other(error.to_string()));
        }
        mark("sidecar_bootstrap_sent");
        let (sender, receiver) = mpsc::channel();
        if let Some(stdout) = stdout {
            let _ = std::thread::Builder::new()
                .name("usenet-sidecar-io".into())
                .spawn(move || {
                    let mut reader = BufReader::new(stdout);
                    let mut line = String::new();
                    let first = match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => None,
                        Ok(_) => Some(line.trim_end_matches(['\n', '\r']).to_owned()),
                    };
                    let _ = sender.send(first);
                    // Upstream keeps stdout open, unread, until stop; draining it here keeps the
                    // pipe open the same way and can never block the engine.
                    drain_quietly(reader);
                });
        }
        match receiver.recv_timeout(self.ready_timeout) {
            Ok(Some(record)) => Ok(record),
            Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => Err(EngineStartError::Other(
                "Usenet engine exited before startup".into(),
            )),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(EngineStartError::Other(
                "Usenet engine did not answer in time".into(),
            )),
        }
    }

    fn is_running(&self) -> bool {
        self.process()
            .as_mut()
            .is_some_and(|engine| matches!(engine.child.try_wait(), Ok(None)))
    }

    fn stop(&self) {
        let Some(mut engine) = self.process().take() else {
            return;
        };
        drop(engine.stdin.take());
        let deadline = Instant::now() + Self::STOP_WAIT;
        loop {
            match engine.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                _ => break,
            }
        }
        let _ = engine.child.kill();
        let _ = engine.child.wait();
    }

    fn clear_nzb_cache(&self) {
        if let Ok(entries) = std::fs::read_dir(self.nzb_cache_dir()) {
            for entry in entries.flatten() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

impl Drop for ProcessEngineHost {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn availability_follows_the_targets_upstream_builds_an_engine_for() {
        let expected = cfg!(target_os = "macos")
            || (cfg!(target_arch = "x86_64") && (cfg!(windows) || cfg!(target_os = "linux")));
        assert_eq!(engine_available(), expected);
        assert_eq!(engine_file_name().ends_with(".exe"), cfg!(windows));
    }

    #[test]
    fn an_override_is_the_only_candidate_when_set() {
        if !engine_available() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("nuvio-usenet-resolve-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bundled = dir.join("bundled");
        std::fs::write(&bundled, b"x").unwrap();
        let missing = dir.join("missing");
        assert_eq!(
            resolve_engine_binary(None, &[missing.clone(), bundled.clone()]),
            Some(bundled.clone())
        );
        // `File(it).takeIf(File::isFile)`: a missing override does not fall back to the bundle.
        assert_eq!(
            resolve_engine_binary(Some(&missing), std::slice::from_ref(&bundled)),
            None
        );
        assert_eq!(resolve_engine_binary(Some(&bundled), &[]), Some(bundled.clone()));
        assert_eq!(resolve_engine_binary(None, &[missing]), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_engine_fails_as_an_engine_problem() {
        let host = ProcessEngineHost::new(|| None, std::env::temp_dir());
        let mut marks = Vec::new();
        let error = host
            .start("{}", &mut |mark| marks.push(mark.to_owned()))
            .unwrap_err();
        match error {
            EngineStartError::Preparation(error) => {
                assert_eq!(error.scope, PreparationScope::Engine);
                assert_eq!(error.message, "The Usenet engine is missing from this build.");
            }
            EngineStartError::Other(other) => panic!("unexpected {other}"),
        }
        assert!(marks.is_empty());
        assert!(!host.is_running());
    }

    #[test]
    fn the_nzb_cache_lives_under_the_cache_directory() {
        let host = ProcessEngineHost::new(|| None, PathBuf::from("cache-root"));
        assert_eq!(
            PathBuf::from(host.nzb_cache_dir()),
            PathBuf::from("cache-root").join("usenet-nzb")
        );
        assert!(host.certificates().is_empty());
    }
}
