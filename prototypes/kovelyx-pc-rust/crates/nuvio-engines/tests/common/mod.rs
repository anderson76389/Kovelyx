//! A fake Newznab server on loopback for the Usenet tests. No real indexer is ever contacted.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use nuvio_engines::usenet::model::UsenetIndexer;

pub type Handler = dyn Fn(&str) -> (u16, Vec<(String, String)>, String) + Send + Sync;

/// A Newznab server answering by the request's path and query.
pub struct FakeIndexer {
    pub port: u16,
    pub requests: Arc<Mutex<Vec<String>>>,
}

impl FakeIndexer {
    pub fn start(handler: Arc<Handler>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let handler = handler.clone();
                let seen = seen.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let target = line.split_whitespace().nth(1).unwrap_or("").to_owned();
                    let mut agent = String::new();
                    loop {
                        let mut header = String::new();
                        if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                            break;
                        }
                        if let Some(value) = header
                            .strip_prefix("user-agent: ")
                            .or_else(|| header.strip_prefix("User-Agent: "))
                        {
                            agent = value.trim().to_owned();
                        }
                    }
                    seen.lock().unwrap().push(format!("{target} ua={agent}"));
                    let (status, headers, body) = handler(&target);
                    let mut stream = stream;
                    let mut head = format!(
                        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                        body.len()
                    );
                    for (name, value) in headers {
                        head.push_str(&format!("{name}: {value}\r\n"));
                    }
                    let _ = write!(stream, "{head}\r\n{body}");
                });
            }
        });
        Self { port, requests }
    }

    pub fn indexer(&self) -> UsenetIndexer {
        UsenetIndexer {
            id: "fake".into(),
            name: "Fake".into(),
            api_url: format!("http://127.0.0.1:{}", self.port),
            api_key: "TESTKEY".into(),
            api_path: "/api".into(),
            ..Default::default()
        }
    }

    pub fn count(&self, needle: &str) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.contains(needle))
            .count()
    }
}

pub fn item(title: &str, id: usize) -> String {
    format!(
        "<item><title>{title}</title><enclosure url=\"/getnzb/{id}.nzb?apikey=TESTKEY\" length=\"1000\" type=\"application/x-nzb\"/></item>"
    )
}

pub fn page(items: &[String], total: usize) -> String {
    format!(
        "<rss xmlns:newznab=\"x\"><channel><newznab:response total=\"{total}\"/>{}</channel></rss>",
        items.concat()
    )
}

pub const CAPS: &str = r#"<caps><limits max="2"/><searching><search available="yes"/>
<tv-search available="yes" supportedParams="q,season,ep,imdbid"/>
<movie-search available="yes" supportedParams="q,imdbid"/></searching></caps>"#;
