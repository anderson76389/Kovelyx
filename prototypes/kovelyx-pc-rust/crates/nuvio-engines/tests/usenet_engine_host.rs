//! `DesktopUsenetEngineHostTest`: the process host against a stub engine.
//!
//! This test binary has its own `main` (`harness = false`): started with
//! `NUVIO_USENET_STUB_MODE`, it plays the engine — it reads the bootstrap record from stdin,
//! answers the readiness record on stdout and serves `/health` on loopback — so no output of a
//! test harness reaches the host's stdout. Nothing here talks to a real Usenet service.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use nuvio_engines::usenet::engine_host::{EngineStartError, ProcessEngineHost, UsenetEngineHost};

const MODE: &str = "NUVIO_USENET_STUB_MODE";
const RECORD: &str = "NUVIO_USENET_STUB_RECORD";
/// Set to an engine executable (such as the one the shell's build downloaded) to also run the
/// upstream test against it; unset, that test is skipped, as upstream skips it.
const REAL_ENGINE: &str = "NUVIO_USENET_ENGINE";

fn main() {
    if let Ok(mode) = std::env::var(MODE) {
        stub_engine(&mode);
        return;
    }
    let tests: &[(&str, fn())] = &[
        (
            "engine_starts_from_its_bootstrap_requires_its_token_and_stops",
            engine_starts_from_its_bootstrap_requires_its_token_and_stops,
        ),
        (
            "an_engine_that_exits_before_its_readiness_record_fails_to_start",
            an_engine_that_exits_before_its_readiness_record_fails_to_start,
        ),
        (
            "an_engine_that_never_answers_times_out_and_is_stopped",
            an_engine_that_never_answers_times_out_and_is_stopped,
        ),
        (
            "an_engine_that_ignores_its_closed_stdin_is_killed_after_two_seconds",
            an_engine_that_ignores_its_closed_stdin_is_killed_after_two_seconds,
        ),
        (
            "the_real_engine_starts_requires_its_token_and_stops",
            the_real_engine_starts_requires_its_token_and_stops,
        ),
    ];
    let filter: Vec<String> = std::env::args()
        .skip(1)
        .filter(|arg| !arg.starts_with('-'))
        .collect();
    let mut failed = 0;
    for (name, test) in tests {
        if !filter.is_empty() && !filter.iter().any(|wanted| name.contains(wanted.as_str())) {
            continue;
        }
        match std::panic::catch_unwind(test) {
            Ok(()) => println!("test {name} ... ok"),
            Err(_) => {
                println!("test {name} ... FAILED");
                failed += 1;
            }
        }
    }
    if failed > 0 {
        std::process::exit(1);
    }
}

// ---- The stub engine ----

fn stub_engine(mode: &str) {
    let mut stdin = BufReader::new(std::io::stdin());
    let mut bootstrap = String::new();
    stdin.read_line(&mut bootstrap).unwrap();
    // Let the host finish its write so this tests EOF while waiting for readiness.
    if mode == "exit" {
        std::process::exit(3);
    }
    if let Ok(path) = std::env::var(RECORD) {
        std::fs::write(path, bootstrap.trim_end()).unwrap();
    }
    // Noise the host must discard.
    eprintln!("stub engine stderr: nntps://user:secret@provider.invalid:563/10");
    if mode == "silent" {
        drain(stdin);
        return;
    }
    let token = serde_json::from_str::<serde_json::Value>(&bootstrap).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    println!("{{\"protocol\":1,\"port\":{port}}}");
    std::io::stdout().flush().unwrap();
    std::thread::spawn(move || serve_health(listener, &token));
    if mode == "stubborn" {
        loop {
            std::thread::sleep(Duration::from_secs(60));
        }
    }
    // The engine stops when its stdin closes.
    drain(stdin);
}

fn drain(mut input: impl Read) {
    let mut buffer = [0u8; 1024];
    while matches!(input.read(&mut buffer), Ok(read) if read > 0) {}
}

fn serve_health(listener: TcpListener, token: &str) {
    for stream in listener.incoming().flatten() {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut authorized = false;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                break;
            }
            if line.trim_end() == format!("Authorization: Bearer {token}") {
                authorized = true;
            }
        }
        let status = if authorized { "200 OK" } else { "401 Unauthorized" };
        let mut stream = stream;
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
    }
}

// ---- Helpers ----

fn stub_host(mode: &str, ready_timeout: Duration) -> ProcessEngineHost {
    // SAFETY: the tests run one after another on this thread; the child inherits the variable.
    unsafe { std::env::set_var(MODE, mode) };
    let exe = std::env::current_exe().unwrap();
    ProcessEngineHost::with_ready_timeout(move || Some(exe.clone()), std::env::temp_dir(), ready_timeout)
}

fn bootstrap(token: &str) -> String {
    serde_json::json!({
        "token": token,
        "certificates": [],
        "memoryMiB": 128,
        "nzbCacheDir": std::env::temp_dir().join("usenet-nzb-test").to_string_lossy(),
    })
    .to_string()
}

fn health(port: u16, token: Option<&str>) -> u16 {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let auth = token
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    write!(
        stream,
        "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}Connection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response.split_whitespace().nth(1).unwrap().parse().unwrap()
}

fn ready_port(record: &str) -> u16 {
    let ready: serde_json::Value = serde_json::from_str(record).unwrap();
    assert_eq!(ready["protocol"], 1);
    ready["port"].as_u64().unwrap() as u16
}

fn wait_until(deadline: Duration, condition: impl Fn() -> bool) -> bool {
    let end = Instant::now() + deadline;
    while Instant::now() < end {
        if condition() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    condition()
}

// ---- Tests ----

fn engine_starts_from_its_bootstrap_requires_its_token_and_stops() {
    let record = std::env::temp_dir().join(format!("nuvio-usenet-stub-{}.json", std::process::id()));
    // SAFETY: as in `stub_host`.
    unsafe { std::env::set_var(RECORD, &record) };
    let host = stub_host("ready", ProcessEngineHost::READY_TIMEOUT);
    let token = "a".repeat(48);
    let mut marks = Vec::new();
    let ready = host
        .start(&bootstrap(&token), &mut |mark| marks.push(mark.to_owned()))
        .unwrap();
    unsafe { std::env::remove_var(RECORD) };
    let port = ready_port(&ready);
    assert_eq!(marks, ["sidecar_spawned", "sidecar_bootstrap_sent"]);
    assert!(host.is_running());
    assert_eq!(health(port, Some(&token)), 200);
    assert_eq!(health(port, None), 401);
    // The engine read exactly the bootstrap record, on one line.
    let received: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&record).unwrap()).unwrap();
    assert_eq!(received["token"], token.as_str());
    let _ = std::fs::remove_file(&record);
    let started = Instant::now();
    host.stop();
    assert!(!host.is_running());
    // Closing stdin stopped it: no kill after the two-second wait was needed.
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err() || !host.is_running());
}

fn an_engine_that_exits_before_its_readiness_record_fails_to_start() {
    let host = stub_host("exit", ProcessEngineHost::READY_TIMEOUT);
    let error = host.start(&bootstrap("x"), &mut |_| {}).unwrap_err();
    assert!(
        matches!(&error, EngineStartError::Other(message) if message == "Usenet engine exited before startup")
    );
    assert!(wait_until(Duration::from_secs(5), || !host.is_running()));
    host.stop();
}

fn an_engine_that_never_answers_times_out_and_is_stopped() {
    let host = stub_host("silent", Duration::from_millis(500));
    let started = Instant::now();
    let error = host.start(&bootstrap("x"), &mut |_| {}).unwrap_err();
    assert!(matches!(error, EngineStartError::Other(_)));
    assert!(started.elapsed() >= Duration::from_millis(500));
    // The sidecar stops a host whose start failed; the process is still owned and goes.
    assert!(host.is_running());
    host.stop();
    assert!(!host.is_running());
}

fn an_engine_that_ignores_its_closed_stdin_is_killed_after_two_seconds() {
    let host = stub_host("stubborn", ProcessEngineHost::READY_TIMEOUT);
    host.start(&bootstrap("x"), &mut |_| {}).unwrap();
    let started = Instant::now();
    host.stop();
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(1900), "stopped after {waited:?}");
    assert!(waited < Duration::from_secs(10));
    assert!(!host.is_running());
}

fn the_real_engine_starts_requires_its_token_and_stops() {
    // A computer without one skips the test, as upstream does.
    let Some(engine) = std::env::var_os(REAL_ENGINE).map(PathBuf::from) else {
        return;
    };
    assert!(nuvio_engines::usenet::engine_host::engine_available());
    let cache = std::env::temp_dir().join(format!("nuvio-usenet-real-{}", std::process::id()));
    let host = ProcessEngineHost::new(move || Some(engine.clone()), cache.clone());
    let token = "a".repeat(48);
    let mut marks = Vec::new();
    let bootstrap = serde_json::json!({
        "token": token,
        "certificates": [],
        "memoryMiB": 128,
        "nzbCacheDir": host.nzb_cache_dir(),
    })
    .to_string();
    let ready = host
        .start(&bootstrap, &mut |mark| marks.push(mark.to_owned()))
        .unwrap();
    let port = ready_port(&ready);
    assert_eq!(marks, ["sidecar_spawned", "sidecar_bootstrap_sent"]);
    assert!(host.is_running());
    assert_eq!(health(port, Some(&token)), 200);
    assert_eq!(health(port, None), 401);
    host.stop();
    assert!(!host.is_running());
    let _ = std::fs::remove_dir_all(cache);
}
