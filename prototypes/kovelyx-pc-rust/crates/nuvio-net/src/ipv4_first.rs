//! `DesktopIPv4FirstDns` (`core/network/DesktopIPv4FirstDns.kt`): the upstream desktop OkHttp
//! client (`AddonPlatform.desktop.kt`, used for addons, plugin fetches and `httpRequestRaw`) looks
//! names up with the system resolver and sorts every IPv4 address before the IPv6 ones.
//!
//! Without it the system order decides, which puts IPv6 first on a host with an IPv6 address.
//! hyper's Happy Eyeballs then connects over IPv6 and keeps that connection even when nothing
//! comes back over it (a broken IPv6 path that still completes the TCP handshake, as on some VPS
//! and tunnel setups): every request to that server waited until its timeout, while the official
//! app on the same PC answered over IPv4 at once (TST-18). With IPv4 first, hyper starts with
//! IPv4 and tries IPv6 only 300 ms later, like OkHttp with this order.

use std::collections::HashMap;
use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

/// Resolves a host name to its addresses (port 0).
pub type Lookup = Arc<dyn Fn(&str) -> io::Result<Vec<SocketAddr>> + Send + Sync>;

/// How long a successful lookup is reused: `InetAddress.getAllByName`, which OkHttp's
/// `Dns.SYSTEM` calls, keeps one for 30 s (`networkaddress.cache.ttl`), so upstream does not ask
/// the system resolver again for each request to the same addon.
pub const LOOKUP_CACHE_TTL: Duration = Duration::from_secs(30);

type LookupCache = Arc<Mutex<HashMap<String, (Instant, Vec<SocketAddr>)>>>;

/// Every IPv4 address first, each family in the order the resolver gave (`sortedBy`, stable).
pub fn ipv4_first(mut addrs: Vec<SocketAddr>) -> Vec<SocketAddr> {
    addrs.sort_by_key(SocketAddr::is_ipv6);
    addrs
}

/// The system resolver (`getaddrinfo`, as `Dns.SYSTEM`) with [`ipv4_first`] applied and its
/// answers kept for [`LOOKUP_CACHE_TTL`].
pub struct Ipv4FirstResolver {
    lookup: Lookup,
    ttl: Duration,
    cache: LookupCache,
}

impl std::fmt::Debug for Ipv4FirstResolver {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Ipv4FirstResolver")
    }
}

impl Ipv4FirstResolver {
    /// The one system resolver every client shares, so they share its cache like the JVM's.
    pub fn system() -> Arc<Self> {
        static SYSTEM: OnceLock<Arc<Ipv4FirstResolver>> = OnceLock::new();
        Arc::clone(SYSTEM.get_or_init(|| {
            Self::with_lookup(Arc::new(|host| {
                (host, 0).to_socket_addrs().map(Iterator::collect)
            }))
        }))
    }

    /// A resolver over another lookup (tests).
    pub fn with_lookup(lookup: Lookup) -> Arc<Self> {
        Self::with_lookup_and_ttl(lookup, LOOKUP_CACHE_TTL)
    }

    pub fn with_lookup_and_ttl(lookup: Lookup, ttl: Duration) -> Arc<Self> {
        Arc::new(Self {
            lookup,
            ttl,
            cache: Arc::new(Mutex::new(HashMap::new())),
        })
    }
}

fn cached(cache: &LookupCache, ttl: Duration, host: &str) -> Option<Vec<SocketAddr>> {
    let mut cache = cache.lock().unwrap_or_else(|error| error.into_inner());
    let now = Instant::now();
    cache.retain(|_, (at, _)| now.saturating_duration_since(*at) < ttl);
    cache.get(host).map(|(_, addrs)| addrs.clone())
}

impl Resolve for Ipv4FirstResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let lookup = Arc::clone(&self.lookup);
        let cache = Arc::clone(&self.cache);
        let ttl = self.ttl;
        let host = name.as_str().to_owned();
        Box::pin(async move {
            if let Some(addrs) = cached(&cache, ttl, &host) {
                let addrs: Addrs = Box::new(addrs.into_iter());
                return Ok(addrs);
            }
            let looked_up = host.clone();
            let addrs = tokio::task::spawn_blocking(move || lookup(&looked_up))
                .await
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?;
            let addrs = ipv4_first(addrs);
            if !addrs.is_empty() {
                cache
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .insert(host, (Instant::now(), addrs.clone()));
            }
            let addrs: Addrs = Box::new(addrs.into_iter());
            Ok(addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A lookup is reused for the TTL, as the JVM does, and done again after it.
    #[tokio::test]
    async fn lookups_are_reused_for_their_ttl() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        let resolver = Ipv4FirstResolver::with_lookup_and_ttl(
            Arc::new(move |_| {
                counted.fetch_add(1, Ordering::SeqCst);
                Ok(vec!["[::1]:0".parse().unwrap(), "127.0.0.1:0".parse().unwrap()])
            }),
            Duration::from_millis(200),
        );
        for _ in 0..3 {
            let addrs: Vec<SocketAddr> = resolver
                .resolve(Name::from_str("addon.invalid").unwrap())
                .await
                .unwrap()
                .collect();
            assert_eq!(addrs[0].to_string(), "127.0.0.1:0");
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        tokio::time::sleep(Duration::from_millis(250)).await;
        let _ = resolver
            .resolve(Name::from_str("addon.invalid").unwrap())
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn ipv4_addresses_come_first_in_their_order() {
        let addrs: Vec<SocketAddr> = ["[::1]:0", "10.0.0.2:0", "[2001:db8::1]:0", "10.0.0.1:0"]
            .into_iter()
            .map(|addr| addr.parse().unwrap())
            .collect();
        let sorted: Vec<String> = ipv4_first(addrs)
            .into_iter()
            .map(|addr| addr.to_string())
            .collect();
        assert_eq!(sorted, ["10.0.0.2:0", "10.0.0.1:0", "[::1]:0", "[2001:db8::1]:0"]);
    }

    /// TST-18: a dual-stack name whose IPv6 path connects but never answers. The resolver lists
    /// IPv6 first, as `getaddrinfo` does on a host with IPv6; the IPv4 server answers at once. With
    /// the system order the request went to IPv6 and hung until the timeout.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_dual_stack_host_with_a_silent_ipv6_path_answers_over_ipv4() {
        let ipv4 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = ipv4.local_addr().unwrap().port();
        let Ok(ipv6) = tokio::net::TcpListener::bind(("::1", port)).await else {
            eprintln!("no IPv6 loopback here: skipped");
            return;
        };
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = ipv6.accept().await {
                held.push(stream);
            }
        });
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = ipv4.accept().await {
                tokio::spawn(async move {
                    let mut buffer = [0u8; 2048];
                    let _ = stream.read(&mut buffer).await;
                    let _ = stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                        .await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        let lookup: Lookup =
            Arc::new(|_| Ok(vec!["[::1]:0".parse().unwrap(), "127.0.0.1:0".parse().unwrap()]));
        let config = crate::NetConfig {
            timeout: Duration::from_secs(5),
            ..crate::NetConfig::default()
        };
        let client =
            crate::HttpClient::with_resolver(config, Ipv4FirstResolver::with_lookup(lookup)).unwrap();
        let started = Instant::now();
        let (body, timing) = client
            .get_text_timed(
                &format!("http://dual-stack.invalid:{port}/stream/movie/tt1.json"),
                &[],
                false,
            )
            .await
            .expect("answered over IPv4");
        assert_eq!(body, "{}");
        assert_eq!(timing.family(), "IPv4");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }
}
