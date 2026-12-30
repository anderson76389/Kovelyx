//! `UsenetSidecar` against a stubbed engine API on loopback: the host answers the readiness record
//! of an in-process HTTP server that plays the engine's control endpoints. No real engine, indexer
//! or provider is used.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use nuvio_core::streams::StreamItem;
use nuvio_engines::usenet::engine_host::{EngineStartError, UsenetEngineHost};
use nuvio_engines::usenet::engine_urls;
use nuvio_engines::usenet::error::PreparationScope;
use nuvio_engines::usenet::model::UsenetConfiguration;
use nuvio_engines::usenet::sidecar::UsenetSidecar;
use nuvio_engines::usenet::stats_models::NoStats;
use nuvio_engines::usenet::unplayable::{UnplayableReleaseStorage, UnplayableReleases};

const SESSION: &str = "0123456789abcdef0123456789abcdef0123456789abcdef";

/// The engine's control API: opens answer a session unless the NZB says `fail`, which the engine
/// refuses with a missing-article failure.
struct StubEngine {
    port: u16,
    requests: Arc<Mutex<Vec<(String, String, String)>>>,
}

impl StubEngine {
    fn start(token: Arc<Mutex<String>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let seen = seen.clone();
                let token = token.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let mut parts = line.split_whitespace();
                    let method = parts.next().unwrap_or_default().to_owned();
                    let path = parts.next().unwrap_or_default().to_owned();
                    let mut length = 0usize;
                    let mut authorized = false;
                    loop {
                        let mut header = String::new();
                        if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                            break;
                        }
                        let lower = header.to_lowercase();
                        if let Some(value) = lower.strip_prefix("content-length:") {
                            length = value.trim().parse().unwrap_or(0);
                        }
                        if lower.trim()
                            == format!("authorization: bearer {}", token.lock().unwrap()).to_lowercase()
                        {
                            authorized = true;
                        }
                    }
                    let mut body = vec![0u8; length];
                    reader.read_exact(&mut body).unwrap();
                    let body = String::from_utf8_lossy(&body).into_owned();
                    seen.lock()
                        .unwrap()
                        .push((method.clone(), path.clone(), body.clone()));
                    let (status, headers, answer) = if !authorized {
                        ("401 Unauthorized", String::new(), String::new())
                    } else if method == "POST" && body.contains("\"nzbUrl\":\"https://indexer.invalid/fail") {
                        (
                            "422 Unprocessable",
                            "X-Usenet-Failure: missing-article\r\nX-Usenet-Providers: {}\r\n".to_owned(),
                            "articles missing".to_owned(),
                        )
                    } else if method == "POST" {
                        (
                            "200 OK",
                            String::new(),
                            format!(
                                r#"{{"id":"{SESSION}","path":"/stream/{SESSION}/A Movie.mkv","filename":"A Movie.mkv","size":1234,"subtitles":[{{"id":0,"filename":"en.srt","lang":"en"}}],"startup":{{"nzbCache":{{"lookup":"miss"}}}}}}"#
                            ),
                        )
                    } else {
                        ("200 OK", String::new(), "{}".to_owned())
                    };
                    let mut stream = stream;
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                        answer.len()
                    );
                });
            }
        });
        Self { port, requests }
    }
}

/// A host that "starts" the stub engine: it keeps the bootstrap token and answers its port.
struct StubHost {
    engine_port: u16,
    token: Arc<Mutex<String>>,
    running: AtomicBool,
    starts: Mutex<usize>,
}

impl UsenetEngineHost for StubHost {
    fn nzb_cache_dir(&self) -> String {
        "nzb-cache".into()
    }
    fn certificates(&self) -> Vec<String> {
        Vec::new()
    }
    fn start(&self, bootstrap: &str, mark: &mut dyn FnMut(&str)) -> Result<String, EngineStartError> {
        let bootstrap: serde_json::Value = serde_json::from_str(bootstrap).unwrap();
        assert_eq!(bootstrap["memoryMiB"], 144);
        assert_eq!(bootstrap["token"].as_str().unwrap().len(), 64);
        *self.token.lock().unwrap() = bootstrap["token"].as_str().unwrap().to_owned();
        mark("sidecar_spawned");
        self.running.store(true, Ordering::Release);
        *self.starts.lock().unwrap() += 1;
        Ok(format!("{{\"protocol\":1,\"port\":{}}}", self.engine_port))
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

fn release(nzb: &str) -> StreamItem {
    StreamItem {
        name: Some("1080p".into()),
        title: Some("A.Movie.2020.1080p.WEB-DL-GRP".into()),
        addon_name: "Built-in Usenet".into(),
        addon_id: "builtin:usenet".into(),
        nzb_url: Some(nzb.into()),
        nzb_servers: vec!["nntps://user:secret@news.invalid:563/20?priority=1".into()],
        ..Default::default()
    }
}

#[test]
fn a_release_opens_as_an_engine_session_and_its_failures_are_remembered() {
    let token = Arc::new(Mutex::new(String::new()));
    let engine = StubEngine::start(token.clone());
    let host = Arc::new(StubHost {
        engine_port: engine.port,
        token,
        running: AtomicBool::new(false),
        starts: Mutex::new(0),
    });
    let unplayable = Arc::new(UnplayableReleases::new(
        Arc::new(Memory::default()),
        Arc::new(|| 1_000),
    ));
    let reports = Arc::new(Mutex::new(Vec::<String>::new()));
    let saved = reports.clone();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let sidecar = UsenetSidecar::new(
        host.clone(),
        Arc::new(UsenetConfiguration::default),
        unplayable.clone(),
        Arc::new(NoStats),
        Arc::new(move |report| saved.lock().unwrap().push(report)),
        Arc::new(|| 1_000),
        runtime.handle().clone(),
    );
    runtime.block_on(async {
        let resolved = sidecar
            .resolve(&release("https://indexer.invalid/get?id=1"), None, None, Some(1))
            .await
            .unwrap();
        let url = resolved.url.clone().unwrap();
        assert_eq!(
            url,
            format!("http://127.0.0.1:{}/stream/{SESSION}/A%20Movie.mkv", engine.port)
        );
        assert!(engine_urls::is_session(&url));
        // The servers carry credentials and are not kept with the playable stream.
        assert!(resolved.nzb_servers.is_empty());
        assert_eq!(resolved.behavior_hints.filename.as_deref(), Some("A Movie.mkv"));
        assert_eq!(resolved.behavior_hints.video_size, Some(1234));
        assert_eq!(
            resolved.external_subtitles[0].url,
            format!("http://127.0.0.1:{}/subtitle/{SESSION}/0/en.srt", engine.port)
        );
        let open = engine.requests.lock().unwrap()[0].clone();
        assert_eq!((open.0.as_str(), open.1.as_str()), ("POST", "/sessions"));
        let body: serde_json::Value = serde_json::from_str(&open.2).unwrap();
        assert_eq!(body["cacheScope"], "unscoped");
        assert_eq!(body["legacyCacheScope"], "1");
        assert!(
            body["headers"]["User-Agent"]
                .as_str()
                .unwrap()
                .starts_with("NuvioDesktop/")
        );
        assert_eq!(body["config"]["profile"], "balanced");

        // The first frame remembers the release as played and saves the startup report.
        sidecar.first_frame(&url);
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(unplayable.played_stream(&release("https://indexer.invalid/get?id=1")));
        assert!(reports.lock().unwrap()[0].contains("first_frame"));

        // A release the engine refuses is remembered as unplayable with these providers.
        let error = sidecar
            .resolve(&release("https://indexer.invalid/fail"), None, None, Some(1))
            .await
            .unwrap_err();
        assert_eq!(error.failure.as_deref(), Some("missing-article"));
        assert_eq!(error.scope, PreparationScope::Source);
        assert!(unplayable.contains_stream(&release("https://indexer.invalid/fail")));

        // Leaving the player releases its session.
        sidecar.release(Some(&url)).await.unwrap();
        assert!(
            engine
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|(method, path, _)| method == "DELETE" && path == &format!("/sessions/{SESSION}"))
        );
        // One engine served every open.
        assert_eq!(*host.starts.lock().unwrap(), 1);
        sidecar.shutdown().await;
        assert!(!host.is_running());
    });
}
