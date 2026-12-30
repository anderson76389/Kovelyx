//! RUS-01 regression: the Usenet HTTP client never uses a proxy, as upstream's Ktor CIO client.
//! With `HTTP_PROXY` set, the sidecar's `POST /sessions` (bearer token, provider credentials,
//! indexer key) and a plain request of `usenet_http_client` (the HEAD probe, the indexers) must
//! reach the loopback server directly, and the proxy must get nothing.
//!
//! Own test binary: it sets `HTTP_PROXY` for the whole process. Only loopback sockets are used.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nuvio_core::streams::StreamItem;
use nuvio_engines::usenet::engine_host::{EngineStartError, UsenetEngineHost};
use nuvio_engines::usenet::model::UsenetConfiguration;
use nuvio_engines::usenet::newznab::client::usenet_http_client;
use nuvio_engines::usenet::sidecar::UsenetSidecar;
use nuvio_engines::usenet::stats_models::NoStats;
use nuvio_engines::usenet::unplayable::{UnplayableReleaseStorage, UnplayableReleases};

/// A loopback server that records the request line, headers and body of every request and
/// answers `status` with an empty body.
fn recorder(status: &'static str) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let log = log.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                let mut length = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap_or(0);
                    }
                    head.push_str(&line);
                }
                let mut body = vec![0u8; length];
                let _ = reader.read_exact(&mut body);
                log.lock()
                    .unwrap()
                    .push(format!("{head}\r\n{}", String::from_utf8_lossy(&body)));
                let mut stream = stream;
                let _ = stream.write_all(
                    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes(),
                );
            });
        }
    });
    (port, seen)
}

/// A host whose "engine" is the recording server on `port`.
struct ReadyHost {
    port: u16,
    running: AtomicBool,
}

impl UsenetEngineHost for ReadyHost {
    fn nzb_cache_dir(&self) -> String {
        "nzb-cache".into()
    }
    fn certificates(&self) -> Vec<String> {
        Vec::new()
    }
    fn start(&self, _bootstrap: &str, _mark: &mut dyn FnMut(&str)) -> Result<String, EngineStartError> {
        self.running.store(true, Ordering::Release);
        Ok(format!("{{\"protocol\":1,\"port\":{}}}", self.port))
    }
    fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }
    fn stop(&self) {
        self.running.store(false, Ordering::Release);
    }
    fn clear_nzb_cache(&self) {}
}

#[derive(Default)]
struct Memory(Mutex<Option<String>>);

impl UnplayableReleaseStorage for Memory {
    fn load(&self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }
    fn save(&self, value: &str) {
        *self.0.lock().unwrap() = Some(value.to_owned());
    }
}

#[test]
fn usenet_requests_never_go_through_an_http_proxy() {
    let (proxy_port, proxied) = recorder("502 Bad Gateway");
    let (engine_port, engine_seen) = recorder("500 Internal Server Error");
    // SAFETY: this test binary has a single test; nothing else reads the environment concurrently.
    unsafe {
        for name in ["NO_PROXY", "no_proxy", "ALL_PROXY", "all_proxy", "REQUEST_METHOD"] {
            std::env::remove_var(name);
        }
        std::env::set_var("HTTP_PROXY", format!("http://127.0.0.1:{proxy_port}"));
        std::env::set_var("http_proxy", format!("http://127.0.0.1:{proxy_port}"));
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let sidecar = UsenetSidecar::new(
        Arc::new(ReadyHost {
            port: engine_port,
            running: AtomicBool::new(false),
        }),
        Arc::new(UsenetConfiguration::default),
        Arc::new(UnplayableReleases::new(
            Arc::new(Memory::default()),
            Arc::new(|| 1_000),
        )),
        Arc::new(NoStats),
        Arc::new(|_| {}),
        Arc::new(|| 1_000),
        runtime.handle().clone(),
    );
    let release = StreamItem {
        name: Some("1080p".into()),
        title: Some("A.Movie.2020.1080p.WEB-DL-GRP".into()),
        addon_name: "Built-in Usenet".into(),
        addon_id: "builtin:usenet".into(),
        nzb_url: Some("https://indexer.invalid/get?id=1&apikey=SECRETKEY123".into()),
        nzb_servers: vec!["nntps://user:secret@news.invalid:563/20?priority=1".into()],
        ..Default::default()
    };
    let result = runtime.block_on(sidecar.resolve(&release, None, None, Some(1)));
    assert!(result.is_err(), "the stub engine refused the open");

    // The HEAD probe and the indexer client use the same builder.
    let probe = runtime.block_on(async {
        usenet_http_client(Duration::from_secs(3), Duration::from_secs(3))
            .head(format!("http://127.0.0.1:{engine_port}/stream/probe"))
            .send()
            .await
    });
    assert!(probe.is_ok(), "the probe reached the loopback server");
    runtime.block_on(sidecar.shutdown());

    let proxied = proxied.lock().unwrap().clone();
    assert!(proxied.is_empty(), "the proxy got requests: {proxied:?}");
    let engine_seen = engine_seen.lock().unwrap().clone();
    let open = engine_seen
        .iter()
        .find(|request| request.starts_with("POST /sessions"))
        .unwrap_or_else(|| panic!("the engine did not get the open: {engine_seen:?}"));
    assert!(open.to_ascii_lowercase().contains("authorization: bearer "));
    assert!(
        engine_seen
            .iter()
            .any(|request| request.starts_with("HEAD /stream/probe")),
        "the engine did not get the probe: {engine_seen:?}"
    );
}
