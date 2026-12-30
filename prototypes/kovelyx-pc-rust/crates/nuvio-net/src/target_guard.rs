//! Local-network target guard for fetches the webview can trigger with an arbitrary URL (SEC-04).
//!
//! Images (`nuvio-img://`) come from addons, plugins, trackers and media servers, so their URLs are
//! not under the user's control. Upstream (Coil) fetches any of them. Here a request may reach a
//! loopback, private, link-local, shared (CGNAT) or unspecified address only when the user
//! configured that host: an installed addon or a media server. LAN media servers and local addons
//! keep working; a URL that only points at `127.0.0.1`, the router or another LAN device is refused.
//!
//! The guard is applied in three places: literal IP hosts before the request
//! ([`LocalTargetGuard::check_url`]), every redirect hop ([`LocalTargetGuard::redirect_policy`]),
//! and host names after DNS resolution ([`GuardedResolver`]), so a public name that resolves to a
//! LAN address is refused as well. Behind a system proxy the proxy resolves names; literal IPs and
//! redirects are still checked.

use std::collections::HashSet;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::sync::{Arc, RwLock};

use reqwest::Url;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};

/// Maximum redirect hops, as `reqwest::redirect::Policy::limited(10)` on the default client.
pub(crate) const MAX_REDIRECTS: usize = 10;

/// Returns the URLs the user configured (addon manifest URLs, media server addresses). Called
/// again whenever a local target is not in the cached allow-list, so a newly added server works
/// without a restart and a removed one stops being allowed.
pub type ConfiguredUrls = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct AllowedHosts {
    hosts: HashSet<String>,
    /// A configured host is `localhost` or a loopback address: every loopback form is allowed
    /// (`localhost`, `127.0.0.1` and `[::1]` reach the same local addon).
    loopback: bool,
}

impl AllowedHosts {
    fn from_urls(urls: &[String]) -> Self {
        let mut allowed = Self::default();
        for url in urls {
            let Some(host) = url_host_key(url) else {
                continue;
            };
            if is_loopback_host(&host) {
                allowed.loopback = true;
            }
            allowed.hosts.insert(host);
        }
        allowed
    }

    fn allows_host(&self, host: &str) -> bool {
        self.hosts.contains(host) || (self.loopback && is_loopback_host(host))
    }

    fn allows_ip(&self, ip: IpAddr) -> bool {
        self.hosts.contains(&ip.to_string()) || (self.loopback && is_loopback_ip(ip))
    }
}

/// The allow-list of configured local hosts plus the source it is rebuilt from.
#[derive(Default)]
pub struct LocalTargetGuard {
    allowed: RwLock<AllowedHosts>,
    source: RwLock<Option<ConfiguredUrls>>,
}

impl fmt::Debug for LocalTargetGuard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalTargetGuard")
            .field(
                "allowed_hosts",
                &self.allowed.read().map(|a| a.hosts.len()).unwrap_or(0),
            )
            .finish()
    }
}

/// Why a target was refused. The message never carries the URL path or query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedTarget(pub String);

impl fmt::Display for BlockedTarget {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for BlockedTarget {}

impl LocalTargetGuard {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// A guard whose allow-list comes from `source` (rebuilt on every miss).
    pub fn with_source(source: ConfiguredUrls) -> Arc<Self> {
        let guard = Self::new();
        guard.set_source(source);
        guard
    }

    pub fn set_source(&self, source: ConfiguredUrls) {
        *self.source.write().expect("target guard source") = Some(source);
        self.refresh();
    }

    fn refresh(&self) -> AllowedHosts {
        let source = self.source.read().expect("target guard source").clone();
        let urls = source.map(|source| source()).unwrap_or_default();
        let allowed = AllowedHosts::from_urls(&urls);
        *self.allowed.write().expect("target guard hosts") = allowed.clone();
        allowed
    }

    fn check(&self, test: impl Fn(&AllowedHosts) -> bool) -> bool {
        if test(&self.allowed.read().expect("target guard hosts")) {
            return true;
        }
        test(&self.refresh())
    }

    /// `true` when `host` (a lowercase name or an IP literal without brackets) is a configured
    /// local host.
    pub fn allows_host(&self, host: &str) -> bool {
        let host = normalize_host(host);
        match host.parse::<IpAddr>() {
            Ok(ip) => self.allows_ip(ip),
            Err(_) => self.check(|allowed| allowed.allows_host(&host)),
        }
    }

    fn allows_ip(&self, ip: IpAddr) -> bool {
        !is_local_ip(ip) || self.check(|allowed| allowed.allows_ip(ip))
    }

    /// Checks a URL before a request or a redirect: only `http`/`https` with a host, and a literal
    /// IP host must be public or configured. Names are checked after resolution.
    pub fn check_url(&self, url: &Url) -> Result<(), BlockedTarget> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(BlockedTarget(format!("scheme {} is not allowed", url.scheme())));
        }
        let Some(host) = url.host_str() else {
            return Err(BlockedTarget("URL has no host".into()));
        };
        let host = normalize_host(host);
        if let Ok(ip) = host.parse::<IpAddr>()
            && !self.allows_ip(ip)
        {
            return Err(BlockedTarget(format!(
                "local network address {host} is not a configured addon or media server"
            )));
        }
        Ok(())
    }

    /// Keeps the addresses `name` may connect to: all of them for a configured host, otherwise
    /// only the public ones (and loopback ones when a loopback host is configured).
    pub fn filter_addrs(&self, name: &str, addrs: Vec<SocketAddr>) -> Result<Vec<SocketAddr>, BlockedTarget> {
        let name = normalize_host(name);
        if addrs.iter().all(|addr| !is_local_ip(addr.ip())) {
            return Ok(addrs);
        }
        if self.check(|allowed| allowed.allows_host(&name)) {
            return Ok(addrs);
        }
        let kept: Vec<SocketAddr> = addrs
            .into_iter()
            .filter(|addr| self.allows_ip(addr.ip()))
            .collect();
        if kept.is_empty() {
            Err(BlockedTarget(format!(
                "{name} resolves to a local network address and is not a configured addon or media server"
            )))
        } else {
            Ok(kept)
        }
    }

    /// `Policy::limited(10)` that also refuses a hop the guard does not allow.
    pub fn redirect_policy(self: &Arc<Self>) -> reqwest::redirect::Policy {
        let guard = Arc::clone(self);
        reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                return attempt.error("too many redirects");
            }
            match guard.check_url(attempt.url()) {
                Ok(()) => attempt.follow(),
                Err(blocked) => attempt.error(blocked),
            }
        })
    }

    pub fn resolver(self: &Arc<Self>) -> GuardedResolver {
        GuardedResolver(Arc::clone(self))
    }
}

/// System DNS resolution (as reqwest's default resolver) followed by
/// [`LocalTargetGuard::filter_addrs`].
#[derive(Debug, Clone)]
pub struct GuardedResolver(Arc<LocalTargetGuard>);

impl Resolve for GuardedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let guard = Arc::clone(&self.0);
        let host = name.as_str().to_string();
        Box::pin(async move {
            let resolved = tokio::task::spawn_blocking(move || {
                let addrs: Vec<SocketAddr> = (host.as_str(), 0).to_socket_addrs()?.collect();
                guard
                    .filter_addrs(&host, addrs)
                    .map_err(|blocked| std::io::Error::new(std::io::ErrorKind::PermissionDenied, blocked))
            })
            .await
            .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?
            .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?;
            // `DesktopIPv4FirstDns`, as on every other client.
            let addrs: Addrs = Box::new(crate::ipv4_first::ipv4_first(resolved).into_iter());
            Ok(addrs)
        })
    }
}

/// Lowercase host without IPv6 brackets or a trailing dot.
fn normalize_host(host: &str) -> String {
    host.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

/// The normalized host of a configured URL (`stremio://` addon URLs included).
pub fn url_host_key(url: &str) -> Option<String> {
    let parsed = Url::parse(url.trim()).ok()?;
    let host = normalize_host(parsed.host_str()?);
    (!host.is_empty()).then_some(host)
}

fn is_loopback_host(host: &str) -> bool {
    host == "localhost" || host.ends_with(".localhost") || host.parse::<IpAddr>().is_ok_and(is_loopback_ip)
}

fn is_loopback_ip(ip: IpAddr) -> bool {
    match canonical_ip(ip) {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => v6.is_loopback(),
    }
}

/// IPv4-mapped (`::ffff:a.b.c.d`), IPv4-compatible and NAT64 (`64:ff9b::/96`) addresses as the
/// IPv4 address they carry.
fn canonical_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return IpAddr::V4(v4);
            }
            let segments = v6.segments();
            let embedded = Ipv4Addr::new(
                (segments[6] >> 8) as u8,
                segments[6] as u8,
                (segments[7] >> 8) as u8,
                segments[7] as u8,
            );
            if segments[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                return IpAddr::V4(embedded);
            }
            if segments[..6] == [0, 0, 0, 0, 0, 0] && !v6.is_loopback() && !v6.is_unspecified() {
                return IpAddr::V4(embedded);
            }
            IpAddr::V6(v6)
        }
        v4 => v4,
    }
}

/// Loopback, private (RFC 1918), link-local, shared CGNAT (`100.64.0.0/10`), "this network"
/// (`0.0.0.0/8`), broadcast and multicast IPv4; loopback, unspecified, unique-local
/// (`fc00::/7`), link-local (`fe80::/10`), site-local (`fec0::/10`) and multicast IPv6.
pub fn is_local_ip(ip: IpAddr) -> bool {
    match canonical_ip(ip) {
        IpAddr::V4(v4) => is_local_v4(v4),
        IpAddr::V6(v6) => is_local_v6(v6),
    }
}

fn is_local_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || a == 0
        || (a == 100 && (64..=127).contains(&b))
}

fn is_local_v6(ip: Ipv6Addr) -> bool {
    let first = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (first & 0xfe00) == 0xfc00
        || (first & 0xffc0) == 0xfe80
        || (first & 0xffc0) == 0xfec0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard_for(urls: &[&str]) -> Arc<LocalTargetGuard> {
        let urls: Vec<String> = urls.iter().map(|url| url.to_string()).collect();
        LocalTargetGuard::with_source(Arc::new(move || urls.clone()))
    }

    fn url(raw: &str) -> Url {
        Url::parse(raw).unwrap()
    }

    #[test]
    fn classifies_local_and_public_addresses() {
        for local in [
            "127.0.0.1",
            "127.8.9.10",
            "10.0.0.5",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.70",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.254",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.251",
            "::1",
            "::",
            "fd00::1",
            "fe80::1",
            "fec0::1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.0.1",
            "64:ff9b::a00:1",
        ] {
            assert!(is_local_ip(local.parse().unwrap()), "{local} should be local");
        }
        for public in [
            "1.1.1.1",
            "8.8.8.8",
            "172.32.0.1",
            "100.128.0.1",
            "2606:4700:4700::1111",
            "::ffff:8.8.8.8",
        ] {
            assert!(!is_local_ip(public.parse().unwrap()), "{public} should be public");
        }
    }

    #[test]
    fn literal_local_hosts_need_a_configured_addon_or_server() {
        let guard = guard_for(&[]);
        for blocked in [
            "http://127.0.0.1:8080/x.jpg",
            "http://192.168.1.10/x.jpg",
            "http://[::1]/x.jpg",
            "http://169.254.169.254/latest/meta-data",
            "http://0.0.0.0:9000/",
            "http://[::ffff:10.0.0.1]/x.png",
        ] {
            assert!(
                guard.check_url(&url(blocked)).is_err(),
                "{blocked} should be refused"
            );
        }
        assert!(guard.check_url(&url("https://image.example.org/p.jpg")).is_ok());
        assert!(guard.check_url(&url("http://93.184.216.34/p.jpg")).is_ok());
        // Names are checked after resolution, not here.
        assert!(guard.check_url(&url("http://localhost:7000/p.jpg")).is_ok());
    }

    #[test]
    fn other_schemes_are_refused() {
        let guard = guard_for(&[]);
        for blocked in [
            "file:///C:/secret.png",
            "ftp://example.org/x.png",
            "data:image/png;base64,AA==",
        ] {
            assert!(
                guard.check_url(&url(blocked)).is_err(),
                "{blocked} should be refused"
            );
        }
    }

    #[test]
    fn configured_media_servers_and_local_addons_stay_reachable() {
        let guard = guard_for(&[
            "http://192.168.1.20:8096",
            "http://nas.local:32400/",
            "http://127.0.0.1:11470/manifest.json",
        ]);
        assert!(
            guard
                .check_url(&url("http://192.168.1.20:8096/Items/1/Images/Primary"))
                .is_ok()
        );
        // Same host, another port (a server that redirects to its HTTPS port).
        assert!(guard.check_url(&url("https://192.168.1.20:8920/x.jpg")).is_ok());
        // Any loopback form reaches the configured local addon.
        assert!(guard.check_url(&url("http://localhost:11470/poster.jpg")).is_ok());
        assert!(guard.check_url(&url("http://[::1]:11470/poster.jpg")).is_ok());
        // Another LAN device stays refused.
        assert!(guard.check_url(&url("http://192.168.1.1/")).is_err());

        let lan: SocketAddr = "192.168.1.30:0".parse().unwrap();
        assert_eq!(guard.filter_addrs("NAS.local.", vec![lan]).unwrap(), vec![lan]);
        assert!(guard.filter_addrs("router.lan", vec![lan]).is_err());
        let loopback: SocketAddr = "127.0.0.1:0".parse().unwrap();
        assert_eq!(
            guard.filter_addrs("localhost", vec![loopback]).unwrap(),
            vec![loopback]
        );
    }

    #[test]
    fn a_public_name_that_resolves_to_the_lan_is_refused() {
        let guard = guard_for(&[]);
        let lan: SocketAddr = "10.1.2.3:0".parse().unwrap();
        let public: SocketAddr = "93.184.216.34:0".parse().unwrap();
        assert!(guard.filter_addrs("rebind.example.org", vec![lan]).is_err());
        assert!(
            guard
                .filter_addrs("localhost", vec!["127.0.0.1:0".parse().unwrap()])
                .is_err()
        );
        // Mixed answers keep only the public address.
        assert_eq!(
            guard
                .filter_addrs("mixed.example.org", vec![lan, public])
                .unwrap(),
            vec![public]
        );
        assert_eq!(
            guard.filter_addrs("cdn.example.org", vec![public]).unwrap(),
            vec![public]
        );
    }

    #[test]
    fn the_allow_list_follows_the_configuration() {
        let urls = Arc::new(RwLock::new(Vec::<String>::new()));
        let source = Arc::clone(&urls);
        let guard = LocalTargetGuard::with_source(Arc::new(move || source.read().unwrap().clone()));
        let target = url("http://192.168.50.2:8096/x.jpg");
        assert!(guard.check_url(&target).is_err());
        urls.write().unwrap().push("http://192.168.50.2:8096".into());
        assert!(
            guard.check_url(&target).is_ok(),
            "a newly added server is allowed without a restart"
        );
        urls.write().unwrap().clear();
        assert!(
            guard.check_url(&url("http://192.168.50.3/")).is_err(),
            "a miss rebuilds the list"
        );
        assert!(
            guard.check_url(&target).is_err(),
            "a removed server is no longer allowed"
        );
    }

    #[test]
    fn configured_hosts_are_read_from_addon_and_server_urls() {
        assert_eq!(
            url_host_key("stremio://Addon.Example.org/manifest.json").as_deref(),
            Some("addon.example.org")
        );
        assert_eq!(
            url_host_key("http://[::1]:7000/manifest.json").as_deref(),
            Some("::1")
        );
        assert_eq!(url_host_key("not a url"), None);
    }
}
