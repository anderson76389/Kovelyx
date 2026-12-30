//! `PlexAccountClientTest.kt` ported.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use super::*;

#[derive(Debug, Clone)]
struct Request {
    method: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
}

struct TestHttp {
    base: String,
    requests: Arc<Mutex<Vec<Request>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl TestHttp {
    fn start(route: impl Fn(&Request) -> (u16, String) + Send + Sync + 'static) -> Self {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let recorded = requests.clone();
        let stopping = stop.clone();
        let handle = std::thread::spawn(move || {
            while !stopping.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let mut buf = Vec::new();
                        let mut tmp = [0u8; 4096];
                        loop {
                            let n = stream.read(&mut tmp).unwrap_or(0);
                            if n == 0 {
                                break;
                            }
                            buf.extend_from_slice(&tmp[..n]);
                            if let Some(marker) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                let head = String::from_utf8_lossy(&buf[..marker]);
                                let content_length = head
                                    .lines()
                                    .find_map(|line| {
                                        let lower = line.to_ascii_lowercase();
                                        lower
                                            .strip_prefix("content-length:")
                                            .and_then(|value| value.trim().parse::<usize>().ok())
                                    })
                                    .unwrap_or(0);
                                if buf.len() >= marker + 4 + content_length {
                                    break;
                                }
                            }
                        }
                        let text = String::from_utf8_lossy(&buf).into_owned();
                        let line = text.lines().next().unwrap_or("");
                        let parts: Vec<&str> = line.split_whitespace().collect();
                        let method = parts.first().copied().unwrap_or("GET").to_string();
                        let target = parts.get(1).copied().unwrap_or("/");
                        let url = url::Url::parse(&format!("http://localhost{target}")).ok();
                        let query: HashMap<String, String> = url
                            .as_ref()
                            .map(|url| {
                                url.query_pairs()
                                    .map(|(key, value)| (key.into_owned(), value.into_owned()))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let mut headers = HashMap::new();
                        for header in text.lines().skip(1) {
                            if header.trim().is_empty() {
                                break;
                            }
                            if let Some((name, value)) = header.split_once(':') {
                                headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
                            }
                        }
                        let request = Request {
                            method,
                            query,
                            headers,
                        };
                        recorded.lock().unwrap().push(request.clone());
                        let (status, body) = route(&request);
                        let response = format!(
                            "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(response.as_bytes());
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            base,
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for TestHttp {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(server) = url::Url::parse(&self.base)
            && let Some(port) = server.port()
        {
            let _ = std::net::TcpStream::connect(("127.0.0.1", port));
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn account(server: &TestHttp, clock: Arc<AtomicI64>) -> PlexAccountClient {
    PlexAccountClient::with_clock(
        PlexClient::new(
            HttpClient::new(nuvio_net::NetConfig::default()).unwrap(),
            "device-1".into(),
            "1.2.3",
        ),
        &server.base,
        &server.base,
        move || clock.load(Ordering::SeqCst),
    )
}

fn owner() -> PlexAccount {
    PlexAccount {
        token: "account-token".into(),
        id: "1".into(),
        uuid: "uuid-owner".into(),
        name: "Paul".into(),
    }
}

#[tokio::test]
async fn starts_a_code_and_waits_until_it_is_linked() {
    let linked = Arc::new(AtomicBool::new(false));
    let linked_route = linked.clone();
    let server = TestHttp::start(move |request| {
        if request.method == "POST" {
            (201, r#"{"id":42,"code":"ABCD","expiresIn":900}"#.into())
        } else if linked_route.load(Ordering::SeqCst) {
            (
                200,
                r#"{"id":42,"code":"ABCD","authToken":"account-token"}"#.into(),
            )
        } else {
            (200, r#"{"id":42,"code":"ABCD"}"#.into())
        }
    });
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let plex = account(&server, clock);
    let pin = plex.start_pin(false).await.unwrap();
    assert_eq!(pin.code, "ABCD");
    assert_eq!(pin.expires_at_ms, 1_900_000);
    assert!(matches!(
        plex.check_pin(&pin).await.unwrap(),
        PlexPinStatus::Waiting
    ));
    linked.store(true, Ordering::SeqCst);
    match plex.check_pin(&pin).await.unwrap() {
        PlexPinStatus::Linked(token) => assert_eq!(token, "account-token"),
        _ => panic!("expected linked"),
    }
    let requests = server.requests();
    let start = &requests[0];
    assert_eq!(start.query.get("strong").map(String::as_str), Some("false"));
    assert_eq!(
        start.headers.get("x-plex-product").map(String::as_str),
        Some("Nuvio")
    );
    assert_eq!(
        start.headers.get("x-plex-client-identifier").map(String::as_str),
        Some("device-1")
    );
}

#[tokio::test]
async fn the_browser_sign_in_page_carries_the_code_and_this_device() {
    let server = TestHttp::start(|_| (201, r#"{"id":42,"code":"long-code-123","expiresIn":1800}"#.into()));
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let plex = account(&server, clock);
    let pin = plex.start_pin(true).await.unwrap();
    let page = plex.auth_page(&pin);
    let requests = server.requests();
    assert_eq!(
        requests.single().query.get("strong").map(String::as_str),
        Some("true")
    );
    assert!(pin.strong);
    assert!(page.starts_with("https://app.plex.tv/auth#?"));
    let fragment = page.split_once("#?").unwrap().1;
    let params: HashMap<String, String> = url::form_urlencoded::parse(fragment.as_bytes())
        .into_owned()
        .collect();
    assert_eq!(params.get("clientID").map(String::as_str), Some("device-1"));
    assert_eq!(params.get("code").map(String::as_str), Some("long-code-123"));
    assert_eq!(
        params.get("context[device][product]").map(String::as_str),
        Some("Nuvio")
    );
}

#[tokio::test]
async fn a_missing_code_counts_as_waiting_until_it_runs_out() {
    let server = TestHttp::start(|_| (404, "".into()));
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let plex = account(&server, clock.clone());
    let pin = PlexPin {
        id: 42,
        code: "ABCD".into(),
        expires_at_ms: 1_001_000,
        strong: false,
    };
    assert!(matches!(
        plex.check_pin(&pin).await.unwrap(),
        PlexPinStatus::Waiting
    ));
    clock.fetch_add(2_000, Ordering::SeqCst);
    assert!(matches!(
        plex.check_pin(&pin).await.unwrap(),
        PlexPinStatus::Expired
    ));
}

#[tokio::test]
async fn lists_servers_with_the_token_each_one_takes() {
    let server = TestHttp::start(|_| {
        (
            200,
            r#"[
                {"name":"Home","provides":"server","clientIdentifier":"m1","owned":true,"connections":[
                  {"address":"192.168.1.20","port":32400,"uri":"https://192-168-1-20.abc.plex.direct:32400","local":true},
                  {"address":"203.0.113.5","port":32400,"uri":"https://203-0-113-5.abc.plex.direct:32400","local":false}]},
                {"name":"Friend","provides":"server","clientIdentifier":"m2","owned":false,"accessToken":"friend-token","connections":[]},
                {"name":"No token","provides":"server","clientIdentifier":"m3","owned":false,"connections":[]},
                {"name":"Phone","provides":"player","clientIdentifier":"p1","owned":true}]"#
                .into(),
        )
    });
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let plex = account(&server, clock);
    let servers = plex.servers("account-token").await.unwrap();
    assert_eq!(
        servers.iter().map(|s| s.machine_id.as_str()).collect::<Vec<_>>(),
        vec!["m1", "m2"]
    );
    assert_eq!(
        servers
            .iter()
            .map(|s| s.access_token.as_str())
            .collect::<Vec<_>>(),
        vec!["account-token", "friend-token"]
    );
    assert_eq!(
        servers[0]
            .addresses
            .iter()
            .map(|a| a.uri.as_str())
            .collect::<Vec<_>>(),
        vec![
            "https://192-168-1-20.abc.plex.direct:32400",
            "http://192.168.1.20:32400",
            "https://203-0-113-5.abc.plex.direct:32400",
        ]
    );
}

#[tokio::test]
async fn an_account_without_plex_home_is_its_only_user() {
    let server = TestHttp::start(|_| (404, "".into()));
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let plex = account(&server, clock);
    let users = plex.home_users(&owner()).await.unwrap();
    assert_eq!(
        users.iter().map(|u| u.uuid.as_str()).collect::<Vec<_>>(),
        vec!["uuid-owner"]
    );
    assert!(users[0].admin);
}

#[tokio::test]
async fn a_wrong_pin_gives_no_user() {
    let server = TestHttp::start(|_| (403, "".into()));
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let plex = account(&server, clock);
    let kid = PlexHomeUser {
        id: "2".into(),
        uuid: "uuid-kid".into(),
        name: "Kid".into(),
        has_pin: true,
        admin: false,
        restricted: true,
    };
    assert!(
        plex.switch_user(&owner(), &kid, Some("1234"))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        server.requests().single().query.get("pin").map(String::as_str),
        Some("1234")
    );
}

#[tokio::test]
async fn the_owner_without_pin_needs_no_switch() {
    let server = TestHttp::start(|_| panic!("no request expected"));
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let plex = account(&server, clock);
    let owner = owner();
    let same = PlexHomeUser {
        id: "1".into(),
        uuid: "uuid-owner".into(),
        name: "Paul".into(),
        has_pin: false,
        admin: true,
        restricted: false,
    };
    let result = plex.switch_user(&owner, &same, None).await.unwrap();
    assert_eq!(
        result.as_ref().map(|account| account.token.as_str()),
        Some("account-token")
    );
    assert_eq!(
        result.as_ref().map(|account| account.uuid.as_str()),
        Some("uuid-owner")
    );
    assert!(server.requests().is_empty());
}

fn server_to_reach() -> PlexServer {
    PlexServer {
        machine_id: "m1".into(),
        name: "Home".into(),
        owned: true,
        access_token: "token".into(),
        addresses: vec![
            PlexAddress {
                uri: "https://203-0-113-5.abc.plex.direct:32400".into(),
                local: false,
                relay: false,
            },
            PlexAddress {
                uri: "http://192.168.1.20:32400".into(),
                local: true,
                relay: false,
            },
            PlexAddress {
                uri: "https://relay.plex.direct:8443".into(),
                local: false,
                relay: true,
            },
            PlexAddress {
                uri: "http://203.0.113.5:32400".into(),
                local: false,
                relay: false,
            },
        ],
        reach: PlexReach::Offline,
        address: None,
    }
}

#[tokio::test]
async fn prefers_the_internet_then_the_home_network_then_relay() {
    let server = TestHttp::start(|_| (500, "".into()));
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let plex = account(&server, clock);
    let reach = server_to_reach();
    let both = plex
        .reach_with(&reach, |_| async { Some("m1".to_string()) })
        .await;
    let home = plex
        .reach_with(&reach, |address| async move {
            address.contains("192.168").then(|| "m1".to_string())
        })
        .await;
    let relay = plex
        .reach_with(&reach, |address| async move {
            address.contains("relay").then(|| "m1".to_string())
        })
        .await;
    let offline = plex
        .reach_with(&reach, |_| async { Some("another-server".to_string()) })
        .await;
    assert_eq!(
        (both.reach, both.address.as_deref()),
        (
            PlexReach::Remote,
            Some("https://203-0-113-5.abc.plex.direct:32400")
        )
    );
    assert_eq!(
        (home.reach, home.address.as_deref()),
        (PlexReach::Local, Some("http://192.168.1.20:32400"))
    );
    assert_eq!(relay.reach, PlexReach::Relay);
    assert_eq!((offline.reach, offline.address), (PlexReach::Offline, None));
}

#[tokio::test]
async fn never_uses_an_unencrypted_address_away_from_home() {
    let server = TestHttp::start(|_| (500, "".into()));
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let plex = account(&server, clock);
    let tried = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = tried.clone();
    plex.reach_with(&server_to_reach(), move |address| {
        seen.lock().unwrap().push(address);
        async { None }
    })
    .await;
    assert!(
        !tried
            .lock()
            .unwrap()
            .contains(&"http://203.0.113.5:32400".to_string())
    );
}

#[tokio::test]
async fn dead_addresses_do_not_use_up_the_time_of_the_others() {
    let server = TestHttp::start(|_| (500, "".into()));
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let plex = account(&server, clock);
    let mut addresses: Vec<PlexAddress> = (0..8)
        .map(|index| PlexAddress {
            uri: format!("https://10-0-0-{index}.abc.plex.direct:32400"),
            local: true,
            relay: false,
        })
        .collect();
    addresses.push(PlexAddress {
        uri: "https://203-0-113-5.abc.plex.direct:32400".into(),
        local: false,
        relay: false,
    });
    let crowded = PlexServer {
        addresses,
        ..server_to_reach()
    };
    let reached = plex
        .reach_with_timeout(
            &crowded,
            |address| async move {
                if address.contains("10-0-0") {
                    futures::future::pending::<Option<String>>().await
                } else {
                    Some("m1".to_string())
                }
            },
            Duration::from_millis(30),
        )
        .await;
    assert_eq!(
        reached.address.as_deref(),
        Some("https://203-0-113-5.abc.plex.direct:32400")
    );
}

trait SingleExt<T> {
    fn single(self) -> T;
}

impl<T> SingleExt<T> for Vec<T> {
    fn single(mut self) -> T {
        assert_eq!(self.len(), 1, "expected exactly one item");
        self.remove(0)
    }
}
