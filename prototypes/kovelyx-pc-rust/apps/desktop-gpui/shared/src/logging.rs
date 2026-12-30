//! The app log: stderr as before, plus a rotating log file testers can send (TST-16..18).
//!
//! Upstream NuvioDesktop only logs to the console (Kermit), so it has no log folder and no
//! Settings action to open one; the port writes its file to:
//!
//! - Windows: `%LOCALAPPDATA%\Kovelyx-Essai\logs`
//! - Linux: `$XDG_STATE_HOME/kovelyx-essai/logs` (`~/.local/state/kovelyx-essai/logs`; inside the Flatpak,
//!   `~/.var/app/<app id>/.local/state/kovelyx-essai/logs`)
//! - macOS: `~/Library/Logs/Kovelyx-Essai`
//!
//! `kovelyx-essai.log` is the current launch. Each launch, and each file that reaches
//! [`MAX_FILE_BYTES`], moves the older files up (`kovelyx-essai.1.log` … `kovelyx-essai.4.log`), so the
//! last [`KEPT_FILES`] files stay. The level is `info` unless `RUST_LOG` says otherwise.
//!
//! Every line passes through [`redact_line`] before it is written: URLs keep only their scheme and
//! host (no path, so no addon manifest with an embedded configuration, and no query), and
//! credentials, e-mail and public addresses, personal folders and the user's own servers are
//! replaced, whatever the module logged ([`nuvio_net::log_privacy`]). A release shows as a code
//! ([`nuvio_net::log_releases`]) except in `debug` lines, which only `RUST_LOG` turns on.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use nuvio_core::paths::HostOs;
pub use nuvio_net::log_privacy::redact_line;
use nuvio_net::log_privacy::{Private, protect};
use nuvio_net::log_releases::hide_releases;

/// The size at which the current file is rotated.
pub const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
/// The current file plus the four before it.
pub const KEPT_FILES: usize = 5;
/// The current file's name.
pub const FILE_NAME: &str = "kovelyx-essai.log";
/// The default filter (`RUST_LOG` replaces it).
pub const DEFAULT_FILTER: &str = "info,tao=warn,wry=warn";

/// The log folder for this OS, from the environment the app starts with.
pub fn log_dir() -> Option<PathBuf> {
    log_dir_for(HostOs::current(), |key| std::env::var_os(key).map(PathBuf::from))
}

/// [`log_dir`] with the OS and the environment passed in.
pub fn log_dir_for(os: HostOs, env: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    // Checked by the rules of `os`, so each branch is testable on any host.
    let absolute = |path: PathBuf| {
        let text = path.to_string_lossy();
        let is_absolute = match os {
            // `Path::is_absolute` follows the host, so a Windows path checked on Linux was never
            // absolute: a drive with a separator (`C:\`, `C:/`) or a UNC or verbatim path.
            HostOs::Windows => {
                let bytes = text.as_bytes();
                (bytes.len() >= 3
                    && bytes[0].is_ascii_alphabetic()
                    && bytes[1] == b':'
                    && matches!(bytes[2], b'\\' | b'/'))
                    || text.starts_with("\\\\")
                    || text.starts_with("//")
            }
            _ => text.starts_with('/'),
        };
        is_absolute.then_some(path)
    };
    let home = || env("HOME").and_then(absolute);
    match os {
        HostOs::Windows => env("LOCALAPPDATA")
            .and_then(absolute)
            .or_else(|| {
                env("USERPROFILE")
                    .and_then(absolute)
                    .map(|home| home.join("AppData").join("Local"))
            })
            .map(|base| base.join(os.app_dir_name()).join("logs")),
        // The XDG base directory spec: a relative `XDG_STATE_HOME` is ignored.
        HostOs::Linux => env("XDG_STATE_HOME")
            .and_then(absolute)
            .or_else(|| home().map(|home| home.join(".local").join("state")))
            .map(|base| base.join(os.app_dir_name()).join("logs")),
        HostOs::MacOs => home().map(|home| home.join("Library").join("Logs").join(os.app_dir_name())),
    }
}

fn rotated_name(index: usize) -> String {
    if index == 0 {
        FILE_NAME.to_owned()
    } else {
        format!("kovelyx-essai.{index}.log")
    }
}

/// Moves `kovelyx-essai.log` to `kovelyx-essai.1.log`, `.1` to `.2` and so on, dropping the oldest.
fn rotate(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(rotated_name(KEPT_FILES - 1)));
    for index in (0..KEPT_FILES - 1).rev() {
        let from = dir.join(rotated_name(index));
        if from.exists() {
            let _ = std::fs::rename(&from, dir.join(rotated_name(index + 1)));
        }
    }
}

/// The current log file, rotated by size.
struct RotatingFile {
    dir: PathBuf,
    file: File,
    written: u64,
}

impl RotatingFile {
    /// A new file for this launch: the previous launch's file becomes `kovelyx-essai.1.log`.
    fn open_for_launch(dir: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        if std::fs::metadata(dir.join(FILE_NAME)).is_ok_and(|meta| meta.len() > 0) {
            rotate(dir);
        }
        Self::open(dir)
    }

    fn open(dir: &Path) -> io::Result<Self> {
        let path = dir.join(FILE_NAME);
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let written = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        Ok(Self {
            dir: dir.to_path_buf(),
            file,
            written,
        })
    }

    fn write_line(&mut self, line: &[u8]) -> io::Result<()> {
        if self.written > 0 && self.written + line.len() as u64 > MAX_FILE_BYTES {
            rotate(&self.dir);
            *self = Self::open(&self.dir)?;
        }
        self.file.write_all(line)?;
        self.written += line.len() as u64;
        Ok(())
    }
}

/// The user's home folder as log lines spell it (`C:\Users\<name>`, `/home/<name>`), shown as `~`
/// so a log sent by a tester does not carry their account name.
fn home_prefixes() -> &'static [String] {
    static HOME: OnceLock<Vec<String>> = OnceLock::new();
    HOME.get_or_init(|| {
        let mut prefixes: Vec<String> = ["USERPROFILE", "HOME"]
            .into_iter()
            .filter_map(|key| std::env::var(key).ok())
            .map(|home| home.trim_end_matches(['\\', '/']).to_owned())
            .filter(|home| home.len() > 3)
            .flat_map(|home| home_spellings(&home))
            .collect();
        prefixes.sort_by_key(|prefix| std::cmp::Reverse(prefix.len()));
        prefixes.dedup();
        prefixes
    })
}

/// `home` with `\`, with `/`, and with each `\` doubled as `{:?}` prints a Windows path.
fn home_spellings(home: &str) -> [String; 3] {
    let backslashes = home.replace('/', "\\");
    [
        backslashes.replace('\\', "\\\\"),
        backslashes,
        home.replace('\\', "/"),
    ]
}

/// Replaces each `homes` prefix with `~` (ASCII case-insensitive, as Windows paths are).
fn replace_home(line: &str, homes: &[String]) -> String {
    let mut line = line.to_owned();
    for home in homes {
        let lower_home = home.to_ascii_lowercase();
        let mut start = 0;
        while let Some(found) = line[start..].to_ascii_lowercase().find(&lower_home) {
            let at = start + found;
            line.replace_range(at..at + home.len(), "~");
            start = at + 1;
        }
    }
    line
}

/// Whether env_logger's `[time LEVEL target] …` record is `debug` or `trace`: those may name a
/// release (LOG-09).
fn is_verbose(record: &str) -> bool {
    let level = record
        .strip_prefix('[')
        .and_then(|record| record.split_whitespace().nth(1));
    matches!(level, Some("DEBUG" | "TRACE"))
}

/// env_logger's pipe: each record arrives whole, is redacted, and goes to stderr and the file.
struct Sink {
    file: Option<RotatingFile>,
}

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // The home folder first: the general folder rule would stop at a space in its name.
        let mut line = redact_line(&replace_home(&String::from_utf8_lossy(buf), home_prefixes()));
        if !is_verbose(&line) {
            line = hide_releases(&line);
        }
        let _ = io::stderr().write_all(line.as_bytes());
        if let Some(file) = self.file.as_mut()
            && file.write_line(line.as_bytes()).is_err()
        {
            // A full disk or a removed folder must not stop the app: the console keeps logging.
            self.file = None;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.as_mut() {
            let _ = file.file.flush();
        }
        io::stderr().flush()
    }
}

/// Keeps the credentials of a stored secret (an API key, or a JSON sign-in with its tokens) out of
/// the log, whatever a service's error text quotes.
pub fn protect_credentials(stored: &str) {
    fn walk(name: &str, value: &serde_json::Value) {
        match value {
            serde_json::Value::Object(fields) => fields.iter().for_each(|(name, value)| walk(name, value)),
            serde_json::Value::Array(items) => items.iter().for_each(|value| walk(name, value)),
            serde_json::Value::String(text) => {
                let name = name.to_ascii_lowercase();
                let holds = |words: &[&str]| words.iter().any(|word| name.contains(word));
                if name.ends_with("type") {
                    // `token_type: "bearer"`.
                } else if holds(&["token", "key", "secret", "password", "code", "pin"]) {
                    protect(Private::Secret, text);
                } else if holds(&["username", "user_name", "email", "slug"]) {
                    protect(Private::User, text);
                }
            }
            _ => {}
        }
    }
    match serde_json::from_str::<serde_json::Value>(stored) {
        Ok(value @ (serde_json::Value::Object(_) | serde_json::Value::Array(_))) => walk("", &value),
        _ => protect(Private::Secret, stored),
    }
}

/// `Kovelyx-Essai <version> (<commit>)`: the build a log comes from (`build.rs` `record_build_commit`).
pub fn build_label() -> String {
    format_build_label(env!("CARGO_PKG_VERSION"), env!("NUVIO_BUILD_COMMIT"))
}

fn format_build_label(version: &str, commit: &str) -> String {
    if commit.is_empty() {
        format!("Kovelyx-Essai {version} (commit unknown)")
    } else {
        format!("Kovelyx-Essai {version} ({commit})")
    }
}

fn started() -> &'static std::time::Instant {
    static STARTED: OnceLock<std::time::Instant> = OnceLock::new();
    STARTED.get_or_init(std::time::Instant::now)
}

/// Milliseconds since the logger started (the app's start), for the start-up timings in the log.
pub fn uptime_ms() -> u128 {
    started().elapsed().as_millis()
}

/// The app's logger, writing to `sink`. `RUST_LOG` is the only way to change the level: there is
/// no setting and no command-line flag for it.
fn logger(sink: Sink) -> env_logger::Builder {
    let mut builder =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(DEFAULT_FILTER));
    builder
        .format_timestamp_millis()
        .target(env_logger::Target::Pipe(Box::new(sink)));
    builder
}

/// Installs the logger; returns the log folder when the file could be opened.
pub fn init() -> Option<PathBuf> {
    started();
    let dir = log_dir();
    let file = dir
        .as_deref()
        .and_then(|dir| RotatingFile::open_for_launch(dir).ok());
    let opened = file.as_ref().map(|file| file.dir.clone());
    nuvio_storage::secrets::observe_secrets(protect_credentials);
    logger(Sink { file }).init();
    match &opened {
        Some(dir) => log::info!(
            "{} on {}: log folder {}",
            build_label(),
            HostOs::current().as_str(),
            dir.display()
        ),
        None => log::warn!("no log file this session: the log folder could not be opened"),
    }
    opened
}

/// Collects what the app logs above `debug` from now on, before the sink sees it: the returned
/// function gives the lines so far.
#[cfg(test)]
pub(crate) fn captured_lines() -> impl Fn() -> Vec<String> {
    static LINES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    struct Capture;
    impl log::Log for Capture {
        fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
            metadata.level() <= log::Level::Info
        }
        fn log(&self, record: &log::Record<'_>) {
            if self.enabled(record.metadata()) {
                LINES
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(record.args().to_string());
            }
        }
        fn flush(&self) {}
    }
    let lines = || {
        LINES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    };
    if log::set_logger(&Capture).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    let start = lines().len();
    move || lines().split_off(start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_keys_and_tokens_are_redacted() {
        for (input, secret) in [
            (
                "GET https://indexer.example/api?t=search&apikey=ABCDEF123456 failed",
                "ABCDEF123456",
            ),
            (
                "fetch http://host.example:8080/stream/movie/tt1.json?token=s3cr3tTOKEN",
                "s3cr3tTOKEN",
            ),
            ("request to https://a.example/x?api_key=k1k2k3k4&b=1", "k1k2k3k4"),
            ("X-Plex-Token=plexsecretvalue in headers", "plexsecretvalue"),
            ("retrying with access_token=abc123def456", "abc123def456"),
            ("refresh_token: rt-0123456789", "rt-0123456789"),
            ("Authorization: Bearer abcdefghijklmnop.qrs", "abcdefghijklmnop"),
            ("password=hunter2hunter2 sent", "hunter2hunter2"),
            ("passkey=0123456789abcdef in tracker", "0123456789abcdef"),
            (
                "signed in as someone.name+tag@mail.example.org",
                "someone.name+tag@mail.example.org",
            ),
            (
                "jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTYifQ.c2lnbmF0dXJl here",
                "eyJzdWIiOiIxMjM0NTYifQ",
            ),
        ] {
            let redacted = redact_line(input);
            assert!(!redacted.contains(secret), "{input:?} -> {redacted:?}");
        }
    }

    #[test]
    fn urls_keep_only_scheme_and_host() {
        // A manifest URL whose path is the addon's configuration (often with a debrid key).
        let line = "installed https://addon.example/eyJrZXkiOiJzZWNyZXQifQ/manifest.json ok";
        assert_eq!(redact_line(line), "installed https://addon.example/<redacted> ok");
        assert_eq!(
            redact_line("open stremio://addon.example/config-SECRET/manifest.json"),
            "open stremio://addon.example/<redacted>"
        );
        assert_eq!(
            redact_line("nntps://user:pa55word@news.example:563 refused"),
            "nntps://news.example:563 refused"
        );
        assert_eq!(
            redact_line("probe https://host.example/ fine"),
            "probe https://host.example/ fine"
        );
        assert_eq!(
            redact_line("magnet:?xt=urn:btih:abcdef&tr=udp%3A%2F%2Ft.example"),
            "magnet:<redacted>"
        );
        assert!(!redact_line("GET HTTPS://Host.example/Path?Key=1").contains("Path"));
    }

    #[test]
    fn plain_lines_are_unchanged() {
        for line in [
            "[2026-12-20T10:00:00.000Z INFO  nuvio::streams] search tt0111161 addon 2/3 answered: 412 streams in 1832 ms",
            "stream search done after 2041 ms (3 groups)",
            "the profile key 1 is active",
        ] {
            assert_eq!(redact_line(line), line);
        }
    }

    #[test]
    fn log_folders_follow_each_os() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(name, _)| *name == key)
                    .map(|(_, value)| PathBuf::from(value))
            }
        };
        assert_eq!(
            log_dir_for(
                HostOs::Windows,
                env(&[("LOCALAPPDATA", "C:\\Users\\u\\AppData\\Local")])
            ),
            Some(
                PathBuf::from("C:\\Users\\u\\AppData\\Local")
                    .join("Kovelyx-Essai")
                    .join("logs")
            )
        );
        // A relative LOCALAPPDATA is ignored; a UNC profile is absolute.
        assert_eq!(
            log_dir_for(
                HostOs::Windows,
                env(&[("LOCALAPPDATA", "AppData\\Local"), ("USERPROFILE", "\\\\srv\\u")])
            ),
            Some(
                PathBuf::from("\\\\srv\\u")
                    .join("AppData")
                    .join("Local")
                    .join("Kovelyx-Essai")
                    .join("logs")
            )
        );
        assert_eq!(
            log_dir_for(HostOs::Linux, env(&[("HOME", "/home/u")])),
            Some(PathBuf::from("/home/u/.local/state/kovelyx-essai/logs"))
        );
        assert_eq!(
            log_dir_for(
                HostOs::Linux,
                env(&[("HOME", "/home/u"), ("XDG_STATE_HOME", "/state")])
            ),
            Some(PathBuf::from("/state/kovelyx-essai/logs"))
        );
        // A relative XDG_STATE_HOME is ignored.
        assert_eq!(
            log_dir_for(
                HostOs::Linux,
                env(&[("HOME", "/home/u"), ("XDG_STATE_HOME", "state")])
            ),
            Some(PathBuf::from("/home/u/.local/state/kovelyx-essai/logs"))
        );
        assert_eq!(
            log_dir_for(HostOs::MacOs, env(&[("HOME", "/Users/u")])),
            Some(PathBuf::from("/Users/u/Library/Logs/Kovelyx-Essai"))
        );
        assert_eq!(log_dir_for(HostOs::Linux, env(&[])), None);
    }

    #[test]
    fn files_rotate_per_launch_and_by_size_keeping_five() {
        let dir = tempfile::tempdir().unwrap();
        for launch in 0..7 {
            let mut file = RotatingFile::open_for_launch(dir.path()).unwrap();
            file.write_line(format!("launch {launch}\n").as_bytes()).unwrap();
        }
        let mut names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "kovelyx-essai.1.log",
                "kovelyx-essai.2.log",
                "kovelyx-essai.3.log",
                "kovelyx-essai.4.log",
                "kovelyx-essai.log"
            ]
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap(),
            "launch 6\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("kovelyx-essai.4.log")).unwrap(),
            "launch 2\n"
        );

        let mut file = RotatingFile::open_for_launch(dir.path()).unwrap();
        let line = vec![b'x'; 1024 * 1024];
        for _ in 0..6 {
            file.write_line(&line).unwrap();
        }
        let current = std::fs::metadata(dir.path().join(FILE_NAME)).unwrap().len();
        assert!(current <= MAX_FILE_BYTES, "{current}");
        assert_eq!(
            std::fs::metadata(dir.path().join("kovelyx-essai.1.log"))
                .unwrap()
                .len(),
            5 * 1024 * 1024
        );
    }

    #[test]
    fn the_first_line_names_the_version_and_commit() {
        assert_eq!(
            format_build_label("0.1.0", "880139fd"),
            "Kovelyx-Essai 0.1.0 (880139fd)"
        );
        assert_eq!(format_build_label("0.1.0", ""), "Kovelyx-Essai 0.1.0 (commit unknown)");
        // This build's own label: the commit is Git's short id when the build had one.
        let commit = env!("NUVIO_BUILD_COMMIT");
        assert!(
            commit.is_empty()
                || commit
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '.')),
            "{commit}"
        );
        assert!(build_label().starts_with(&format!("Kovelyx-Essai {} (", env!("CARGO_PKG_VERSION"))));
    }

    #[test]
    fn the_home_folder_is_shown_as_a_tilde() {
        let homes = vec!["C:\\Users\\Someone".to_owned(), "C:/Users/Someone".to_owned()];
        assert_eq!(
            replace_home(
                "log folder c:\\users\\someone\\AppData\\Local\\Kovelyx-Essai\\logs",
                &homes
            ),
            "log folder ~\\AppData\\Local\\Kovelyx-Essai\\logs"
        );
        assert_eq!(
            replace_home("libmpv C:/Users/Someone/x.dll", &homes),
            "libmpv ~/x.dll"
        );
        // A path printed with `{:?}` doubles each backslash.
        let mut spellings = home_spellings("C:\\Users\\Someone").to_vec();
        spellings.sort_by_key(|prefix| std::cmp::Reverse(prefix.len()));
        assert_eq!(
            replace_home(
                r#"player-ui: Some("\\\\?\\C:\\Users\\Someone\\repo\\player-ui")"#,
                &spellings
            ),
            r#"player-ui: Some("\\\\?\\~\\repo\\player-ui")"#
        );
        assert_eq!(replace_home("nothing here", &homes), "nothing here");
    }

    #[test]
    fn the_sink_writes_redacted_lines() {
        let dir = tempfile::tempdir().unwrap();
        let mut sink = Sink {
            file: Some(RotatingFile::open_for_launch(dir.path()).unwrap()),
        };
        sink.write_all(b"[INFO nuvio::streams] GET https://a.example/k/manifest.json?apikey=SECRETKEY1\n")
            .unwrap();
        sink.flush().unwrap();
        let written = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert_eq!(
            written,
            "[INFO nuvio::streams] GET https://a.example/<redacted>\n"
        );
    }

    /// LOG-07: a provider's stored credentials are hidden in free text, whatever their shape.
    #[test]
    fn stored_credentials_are_hidden_in_free_text() {
        nuvio_storage::secrets::observe_secrets(protect_credentials);
        let dir = tempfile::tempdir().unwrap();
        let database = nuvio_storage::Database::open(&dir.path().join("nuvio.db")).unwrap();
        database
            .set_setting("debrid_example_api_key", "shortkeyaaa")
            .unwrap();
        database
            .set_setting(
                "trakt_auth_state_2",
                r#"{"access_token":"wordytokenbbb","token_type":"bearer","username":"jane-ccc","pending":[{"user_code":"ABCDDD"}],"expires_in":7}"#,
            )
            .unwrap();
        database.set_setting("theme.key", "plainvalue").unwrap();
        assert_eq!(
            logged(
                "plainvalue shortkeyaaa then wordytokenbbb (bearer) by Jane-CCC with ABCDDD, expires_in 7"
            ),
            "plainvalue <secret> then <secret> (bearer) by <user> with <secret>, expires_in 7\n"
        );
    }

    /// Writes `line` through the sink and returns what the log file holds.
    fn logged(line: &str) -> String {
        let dir = tempfile::tempdir().unwrap();
        let mut sink = Sink {
            file: Some(RotatingFile::open_for_launch(dir.path()).unwrap()),
        };
        sink.write_all(format!("{line}\n").as_bytes()).unwrap();
        sink.flush().unwrap();
        std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap()
    }

    /// What the file holds after `lines` go through the app's logger, format and levels included.
    fn recorded(filters: &str, lines: &[(log::Level, String)]) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        let logger = logger(Sink {
            file: Some(RotatingFile::open_for_launch(dir.path()).unwrap()),
        })
        .parse_filters(filters)
        .build();
        for (level, line) in lines {
            log::Log::log(
                &logger,
                &log::Record::builder()
                    .level(*level)
                    .target("nuvio_desktop::player")
                    .args(format_args!("{line}"))
                    .build(),
            );
        }
        log::Log::flush(&logger);
        std::fs::read_to_string(dir.path().join(FILE_NAME))
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// LOG-09: a tester's file never says which release was played, whoever names it, and every
    /// line about one release shows the same code.
    #[test]
    fn release_names_never_reach_the_file() {
        use log::Level::{Debug, Error, Info, Warn};
        use nuvio_core::streams::{StreamBehaviorHints, StreamItem};
        use nuvio_net::log_releases::{release_code, release_label, remember_release};
        let addon = StreamItem {
            name: Some("Addon One 2160p".into()),
            title: Some("Paper Lighthouse\nPaper.Lighthouse.2021.2160p.WEB-DL.x265-GRP\n9 GB".into()),
            addon_name: "Addon One".into(),
            behavior_hints: StreamBehaviorHints {
                filename: Some("Paper.Lighthouse.2021.2160p.WEB-DL.x265-GRP.mkv".into()),
                video_size: Some(9_663_676_416),
                ..Default::default()
            },
            ..Default::default()
        };
        let built_in = StreamItem {
            name: Some("1080p WEB-DL".into()),
            title: Some("Paper.Ferry.S03E04.1080p.WEB-DL.x264-GRP".into()),
            addon_name: "Usenet".into(),
            ..Default::default()
        };
        let lines = [
            // Usenet, debrid, autoplay and the source fallback name the release themselves.
            (Info, format!("start attempt=0 {}", release_label(&addon))),
            (
                Info,
                format!(
                    "source failed to start, falling back to {}",
                    release_label(&addon)
                ),
            ),
            (Info, format!("remembered kind=busy {}", release_label(&built_in))),
            // The engine, libmpv and error texts repeat it.
            (
                Info,
                "failed error=no video in \"Paper.Lighthouse.2021.2160p.WEB-DL.x265-GRP.part01.rar\"".into(),
            ),
            (
                Warn,
                "[file] Cannot open file 'D:\\Media\\Paper Lighthouse 2021 2160p WEB-DL x265-GRP.mkv'".into(),
            ),
            (
                Error,
                "autoplay failed: file not found: /mnt/disk/Paper Ferry (2020)/Paper Ferry.mkv".into(),
            ),
            (
                Warn,
                "torrent Paper_Ferry_S03E04_1080p_WEB_DL_x264_GRP has no peers".into(),
            ),
            (
                Warn,
                "source switch: Paper Lighthouse 2021 2160p WEB-DL x265-GRP is gone".into(),
            ),
        ];
        remember_release(Some(&addon), None, None);
        let file = recorded("info", &lines);
        assert_eq!(file.len(), lines.len());
        let leaks: Vec<&String> = file
            .iter()
            .filter(|line| {
                let line = line.to_lowercase();
                // The folder above is not a release: only its file is.
                ["lighthouse", "ferry.", "ferry_", "grp", "x265"]
                    .iter()
                    .any(|word| line.contains(word))
            })
            .collect();
        assert!(leaks.is_empty(), "{leaks:#?}");
        let first = release_code("Paper.Lighthouse.2021.2160p.WEB-DL.x265-GRP");
        let second = release_code("Paper.Ferry.S03E04.1080p.WEB-DL.x264-GRP");
        assert_ne!(first, second);
        for (index, code) in [
            (0, &first),
            (1, &first),
            (2, &second),
            (3, &first),
            (4, &first),
            (6, &second),
            (7, &first),
        ] {
            assert!(file[index].contains(code.as_str()), "{code} in {}", file[index]);
        }
        // The facts a report needs stay.
        assert!(
            file[0].ends_with(&format!(
                "start attempt=0 release={first} resolution=2160p size=9663676416 from=\"Addon One\""
            )),
            "{}",
            file[0]
        );

        // Only `RUST_LOG` shows the name, and only on the debug lines.
        let line = format!("{first} is \"Paper.Lighthouse.2021.2160p.WEB-DL.x265-GRP\"");
        let both = [(Debug, line.clone()), (Info, line.clone())];
        assert_eq!(recorded(DEFAULT_FILTER, &both).len(), 1);
        let file = recorded("debug", &both);
        assert!(file[0].ends_with(&line), "{}", file[0]);
        assert!(
            file[1].ends_with(&format!("{first} is \"{first}\"")),
            "{}",
            file[1]
        );
    }

    /// LOG-01..LOG-06: shapes the app or a library can log, with invented secrets.
    #[test]
    fn private_values_never_reach_the_file() {
        let mut leaks = Vec::new();
        for (shape, line, secrets) in [
            // LOG-01: credentials in JSON, `{:?}`, header lists and free text.
            (
                "json",
                r#"body {"apikey":"k3yJsonAAA111","user":"jane.roe77"}"#,
                vec!["k3yJsonAAA111", "jane.roe77"],
            ),
            (
                "json spaced",
                r#"body { "access_token" : "k3yJsonBBB222" }"#,
                vec!["k3yJsonBBB222"],
            ),
            (
                "json escaped",
                r#"error "{\"token\":\"k3yEscCCC333\"}""#,
                vec!["k3yEscCCC333"],
            ),
            (
                "json quote in value",
                r#"{"password":"ab\"cd3efgh"} end"#,
                vec!["cd3efgh"],
            ),
            (
                "single quotes",
                "config 'password': 'p4ssSingleDDD'",
                vec!["p4ssSingleDDD"],
            ),
            (
                "debug option",
                r#"Session { token: Some("k3yDebugEEE444"), user_name: "jane.roe77" }"#,
                vec!["k3yDebugEEE444", "jane.roe77"],
            ),
            (
                "header list",
                r#"headers [("X-Api-Key", "k3yHeaderFFF555"), ("Cookie", "sid=c00kieGGG666")]"#,
                vec!["k3yHeaderFFF555", "c00kieGGG666"],
            ),
            (
                "cookie",
                "Set-Cookie: sid=c00kieHHH777; Path=/; other=v4lueIII888",
                vec!["c00kieHHH777", "v4lueIII888"],
            ),
            (
                "digest",
                r#"Authorization: Digest username="jane.roe77", response="d1gestJJJ999""#,
                vec!["jane.roe77", "d1gestJJJ999"],
            ),
            (
                "free text",
                "Invalid token t0kenKKK1234 for user",
                vec!["t0kenKKK1234"],
            ),
            (
                "free text key",
                "the api key 'k3yLLL56789' is not valid",
                vec!["k3yLLL56789"],
            ),
            (
                "path query",
                "GET /api?t=get&r=k3yRssMMM1&i=77012 failed",
                vec!["k3yRssMMM1", "77012"],
            ),
            (
                "user and pass",
                "login user=jane.roe77 pass=p4ssNNN22",
                vec!["jane.roe77", "p4ssNNN22"],
            ),
            // LOG-02: URLs the pattern cut short.
            (
                "json in the path",
                r#"get https://addon.example/{"debrid":"k3yPathOOO333","lang":"pt"}/manifest.json failed"#,
                vec!["k3yPathOOO333", "lang"],
            ),
            (
                "json in a quoted url",
                r#"get "https://addon.example/{"debrid":"k3yPathPPP444"}/manifest.json" failed"#,
                vec!["k3yPathPPP444"],
            ),
            (
                "json in a debug url",
                r#"url: "https://addon.example/{\"debrid\":\"k3yPathQQQ555\"}/manifest.json", kind"#,
                vec!["k3yPathQQQ555"],
            ),
            (
                "apostrophe in the path",
                "open https://files.example/o'brien-k3yRRR666/movie.mkv",
                vec!["brien", "k3yRRR666"],
            ),
            (
                "slash in the password",
                "nntps://jane.roe77:pa/ssW0rd@news.example:563 refused",
                vec!["jane.roe77", "pa/", "ssW0rd"],
            ),
            (
                "hash in the password",
                "nntps://jane.roe77:pa#ssW0rd@news.example:563 refused",
                vec!["jane.roe77", "ssW0rd"],
            ),
            (
                "stream key after userinfo",
                "open rtmp://<redacted>@live.example/app/k3ySSS777 failed",
                vec!["k3ySSS777"],
            ),
            // LOG-03: percent-encoded URLs, configurations and addresses.
            (
                "encoded url",
                "id https%3A%2F%2Faddon.example%2Fk3yTTT888%2Fmanifest.json",
                vec!["k3yTTT888"],
            ),
            (
                "twice encoded url",
                "id https%253A%252F%252Faddon.example%252Fk3yUUU999",
                vec!["k3yUUU999"],
            ),
            (
                "encoded config",
                "path %7B%22debrid%22%3A%22k3yVVV000%22%7D/manifest.json",
                vec!["k3yVVV000"],
            ),
            (
                "encoded mail",
                "account jane.roe%40mail.example missing",
                vec!["jane.roe%40mail"],
            ),
            // LOG-04: values with no name beside them.
            (
                "info hash",
                "resolve 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567 failed",
                vec!["0a1b2c3d4e5f60718293a4b5c6d7e8f901234567"],
            ),
            (
                "bare key",
                "answer: RDk3yABCDEFGH0123456789abcdefgh not allowed",
                vec!["RDk3yABCDEFGH0123456789abcdefgh"],
            ),
            (
                "config in an id",
                "movie eyJkZWJyaWQiOiJrM3lXV1cxMTEifQ_x-0123456789 answered",
                vec!["ZWJyaWQi"],
            ),
            (
                "uuid",
                "account 3f2b8c1e-9d4a-4c7b-8e21-5a6b7c8d9e0f missing",
                vec!["9d4a-4c7b"],
            ),
            // LOG-05: where the person is.
            (
                "public address",
                "server-1: dial tcp 203.0.114.25:563: refused",
                vec!["203.0.114.25"],
            ),
            (
                "public ipv6",
                "dial tcp [2a01:4f8:c17:abcd::25]:563: refused",
                vec!["2a01:4f8"],
            ),
            (
                "home media server",
                "https://203-0-114-25.0123456789abcdef0123456789abcdef.media.example:32400/x",
                vec!["0123456789abcdef0123456789abcdef"],
            ),
            // LOG-06: other spellings of a personal folder.
            (
                "short name",
                r"temp C:\Users\JANERO~1\AppData\Local\Temp\x.srt",
                vec!["JANERO~1"],
            ),
            (
                "another account",
                r"open D:\Users\Jane Roe\Videos\x.mkv",
                vec!["Jane", "Roe"],
            ),
            ("linux home", "open /var/home/janeroe/x.mkv", vec!["janeroe"]),
            (
                "removable drive",
                "open /run/media/janeroe/DISK/x.mkv",
                vec!["janeroe"],
            ),
            ("mac home", "open /Users/janeroe/Movies/x.mkv", vec!["janeroe"]),
        ] {
            let written = logged(line);
            for secret in secrets {
                if written.contains(secret) {
                    leaks.push(format!("{shape}: {secret:?} in {:?}", written.trim_end()));
                }
            }
        }
        assert!(leaks.is_empty(), "{} leaks:\n{}", leaks.len(), leaks.join("\n"));
    }
}
