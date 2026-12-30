//! plex.tv: the code sign-in, the account's servers and its Plex Home users.
//!
//! Ported 1:1 from `PlexAccountClient.kt`, `PlexClient.kt` (headers and status mapping) and the
//! sign-in models of `PlexModels.kt` (`upstream/Dev` @ `3bc13a527`).

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nuvio_net::HttpClient;
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use url::form_urlencoded;

use super::models::ServerFailure;

pub const ACCOUNT_BASE: &str = "https://plex.tv";
pub const CLIENTS_BASE: &str = "https://clients.plex.tv";
pub const LINK_PAGE: &str = "plex.tv/link";
const AUTH_PAGE: &str = "https://app.plex.tv/auth";
const PINS_PATH: &str = "/api/v2/pins";
const USER_PATH: &str = "/api/v2/user";
const RESOURCES_PATH: &str = "/api/v2/resources";
const HOME_USERS_PATH: &str = "/api/v2/home/users";
const IDENTITY_PATH: &str = "/identity";
const REACH_TIMEOUT: Duration = Duration::from_millis(8_000);
const MAX_PROBES: usize = 5;
const MIN_PIN_SECONDS: i64 = 60;
const NO_HOME: &[u16] = &[400, 404];
const WRONG_PIN: &[u16] = &[403, 422];
/// The request timeout of `createApiHttpClient`.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

pub const PRODUCT: &str = "Nuvio";
pub const TOKEN_HEADER: &str = "X-Plex-Token";
const MAX_HEADER: usize = 64;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// A plex.tv sign-in code: a short one is typed at plex.tv/link on another device, a long one is
/// approved in the browser on this device.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlexPin {
    pub id: i64,
    pub code: String,
    pub expires_at_ms: i64,
    pub strong: bool,
}

impl std::fmt::Debug for PlexPin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PlexPin(id={})", self.id)
    }
}

pub enum PlexPinStatus {
    Waiting,
    Expired,
    Linked(String),
}

/// A signed-in Plex account or Plex Home user, with its own token.
#[derive(Clone)]
pub struct PlexAccount {
    pub token: String,
    pub id: String,
    pub uuid: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PlexReach {
    Local,
    Remote,
    Relay,
    Offline,
}

/// One address of a server as plex.tv lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlexAddress {
    pub uri: String,
    pub local: bool,
    pub relay: bool,
}

#[derive(Clone)]
pub struct PlexServer {
    pub machine_id: String,
    pub name: String,
    pub owned: bool,
    pub access_token: String,
    pub addresses: Vec<PlexAddress>,
    pub reach: PlexReach,
    /// The best address that answered: internet first, then home network, then Plex Relay.
    pub address: Option<String>,
}

impl PlexServer {
    pub fn reached(&self, reach: PlexReach, address: Option<String>) -> Self {
        Self {
            reach,
            address,
            ..self.clone()
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlexHomeUser {
    pub id: String,
    pub uuid: String,
    pub name: String,
    pub has_pin: bool,
    pub admin: bool,
    pub restricted: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PinWire {
    id: i64,
    code: String,
    #[serde(rename = "expiresIn")]
    expires_in: i64,
    #[serde(rename = "authToken")]
    auth_token: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AccountWire {
    id: i64,
    uuid: String,
    username: String,
    title: String,
    #[serde(rename = "authToken")]
    auth_token: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ResourceWire {
    name: String,
    provides: String,
    #[serde(rename = "clientIdentifier")]
    client_identifier: String,
    owned: bool,
    #[serde(rename = "accessToken")]
    access_token: Option<String>,
    connections: Vec<ConnectionWire>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ConnectionWire {
    address: String,
    port: i64,
    uri: String,
    local: bool,
    relay: bool,
    #[serde(rename = "IPv6")]
    ipv6: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct HomeUsersWire {
    users: Vec<HomeUserWire>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct HomeUserWire {
    id: i64,
    uuid: String,
    title: String,
    username: Option<String>,
    admin: bool,
    restricted: bool,
    protected: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ContainerReply {
    #[serde(rename = "MediaContainer")]
    container: IdentityContainer,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct IdentityContainer {
    #[serde(rename = "machineIdentifier")]
    machine_identifier: Option<String>,
}

/// `PlexClient`: requests to plex.tv and to Plex Media Server, with the X-Plex-* headers both
/// expect.
#[derive(Clone)]
pub struct PlexClient {
    http: HttpClient,
    pub client_id: String,
    version: String,
}

impl PlexClient {
    pub fn new(http: HttpClient, client_id: String, app_version: &str) -> Self {
        Self {
            http,
            client_id,
            version: app_version.chars().take(MAX_HEADER).collect(),
        }
    }

    /// `PlexClient.headers`. Upstream sends "iOS" on iOS and "Android" everywhere else,
    /// desktop included.
    pub fn headers(&self) -> Vec<(String, String)> {
        let platform = "Android";
        [
            ("X-Plex-Product", PRODUCT.to_string()),
            ("X-Plex-Version", self.version.clone()),
            ("X-Plex-Client-Identifier", self.client_id.clone()),
            ("X-Plex-Platform", platform.to_string()),
            ("X-Plex-Device", platform.to_string()),
            ("X-Plex-Device-Name", format!("{PRODUCT} on {platform}")),
            ("X-Plex-Provides", "player".to_string()),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_string(), header_value(&value)))
        .collect()
    }

    /// `PlexClient.execute`: 2xx and `accepted` statuses come back; others map to a failure.
    pub async fn execute(
        &self,
        method: &str,
        base_url: &str,
        path: &str,
        token: Option<&str>,
        query: &[(&str, Option<String>)],
        accepted: &[u16],
    ) -> Result<(u16, String), ServerFailure> {
        let url = build_url(base_url, path, query).ok_or(ServerFailure::NotFound)?;
        let mut headers = vec![("Accept".to_string(), "application/json".to_string())];
        headers.extend(self.headers());
        if let Some(token) = token {
            headers.push((TOKEN_HEADER.to_string(), header_value(token)));
        }
        let response = self
            .http
            .request(method, &url, &headers, None, REQUEST_TIMEOUT)
            .await
            .map_err(|_| ServerFailure::Unreachable)?;
        let status = response.status;
        if (200..300).contains(&status) || accepted.contains(&status) {
            return Ok((status, response.body));
        }
        Err(match status {
            401 => ServerFailure::AuthRequired,
            403 => ServerFailure::Forbidden,
            404 => ServerFailure::NotFound,
            500..=599 => ServerFailure::Unreachable,
            _ => ServerFailure::Failed,
        })
    }
}

fn header_value(value: &str) -> String {
    value.chars().filter(|c| (' '..='~').contains(c)).collect()
}

fn build_url(base: &str, path: &str, query: &[(&str, Option<String>)]) -> Option<String> {
    let mut url = url::Url::parse(base.trim_end_matches('/')).ok()?;
    let joined = format!("{}{}", url.path().trim_end_matches('/'), path);
    url.set_path(&joined);
    {
        let mut pairs = url.query_pairs_mut();
        for (name, value) in query {
            if let Some(value) = value {
                pairs.append_pair(name, value);
            }
        }
    }
    let mut out = url.to_string();
    if out.ends_with('?') {
        out.pop();
    }
    Some(out)
}

/// `isWebAddress`.
pub fn is_web_address(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return false;
    }
    url::Url::parse(value).ok().is_some_and(|url| {
        matches!(url.scheme(), "http" | "https") && url.host_str().is_some_and(|h| !h.is_empty())
    })
}

fn encode(value: &str) -> String {
    form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

/// `PlexAccountClient`.
#[derive(Clone)]
pub struct PlexAccountClient {
    pub client: PlexClient,
    account_base: String,
    clients_base: String,
    probes: Arc<Semaphore>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl PlexAccountClient {
    pub fn new(client: PlexClient) -> Self {
        Self::with_bases(client, ACCOUNT_BASE, CLIENTS_BASE)
    }

    pub fn with_bases(client: PlexClient, account_base: &str, clients_base: &str) -> Self {
        Self::with_clock(client, account_base, clients_base, now_ms)
    }

    pub fn with_clock(
        client: PlexClient,
        account_base: &str,
        clients_base: &str,
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            client,
            account_base: account_base.to_string(),
            clients_base: clients_base.to_string(),
            probes: Arc::new(Semaphore::new(MAX_PROBES)),
            now: Arc::new(now),
        }
    }

    fn now_ms(&self) -> i64 {
        (self.now)()
    }

    pub async fn start_pin(&self, strong: bool) -> Result<PlexPin, ServerFailure> {
        let started_at = self.now_ms();
        let reply: PinWire = self
            .send(
                "POST",
                &self.account_base,
                PINS_PATH,
                None,
                &[("strong", Some(strong.to_string()))],
            )
            .await?;
        if reply.id <= 0 || reply.code.trim().is_empty() {
            return Err(ServerFailure::Failed);
        }
        Ok(PlexPin {
            id: reply.id,
            code: reply.code,
            expires_at_ms: started_at + reply.expires_in.max(MIN_PIN_SECONDS) * 1_000,
            strong,
        })
    }

    /// Plex's own sign-in page with `pin` filled in; approving there links the pin to the account.
    pub fn auth_page(&self, pin: &PlexPin) -> String {
        let pairs = [
            ("clientID", self.client.client_id.as_str()),
            ("code", pin.code.as_str()),
            ("context[device][product]", PRODUCT),
        ];
        let query = pairs
            .iter()
            .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
            .collect::<Vec<_>>()
            .join("&");
        format!("{AUTH_PAGE}#?{query}")
    }

    /// plex.tv can answer a fresh code with 404 for a moment; that counts as waiting until the
    /// code runs out.
    pub async fn check_pin(&self, pin: &PlexPin) -> Result<PlexPinStatus, ServerFailure> {
        let path = format!("{PINS_PATH}/{}", pin.id);
        let reply: PinWire = match self.send("GET", &self.account_base, &path, None, &[]).await {
            Ok(reply) => reply,
            Err(ServerFailure::NotFound) => {
                return Ok(if self.now_ms() >= pin.expires_at_ms {
                    PlexPinStatus::Expired
                } else {
                    PlexPinStatus::Waiting
                });
            }
            Err(failure) => return Err(failure),
        };
        let token = reply.auth_token.filter(|t| !t.trim().is_empty());
        Ok(match token {
            Some(token) => PlexPinStatus::Linked(token),
            None if self.now_ms() >= pin.expires_at_ms => PlexPinStatus::Expired,
            None => PlexPinStatus::Waiting,
        })
    }

    pub async fn account(&self, token: &str) -> Result<PlexAccount, ServerFailure> {
        let reply: AccountWire = self
            .send("GET", &self.account_base, USER_PATH, Some(token), &[])
            .await?;
        if reply.id <= 0 {
            return Err(ServerFailure::Failed);
        }
        let name = if reply.title.trim().is_empty() {
            reply.username
        } else {
            reply.title
        };
        Ok(PlexAccount {
            token: token.to_string(),
            id: reply.id.to_string(),
            uuid: reply.uuid,
            name,
        })
    }

    /// The Plex Media Servers `token` can use, each with the token it takes.
    pub async fn servers(&self, token: &str) -> Result<Vec<PlexServer>, ServerFailure> {
        let resources: Vec<ResourceWire> = self
            .send(
                "GET",
                &self.clients_base,
                RESOURCES_PATH,
                Some(token),
                &[
                    ("includeHttps", Some("1".into())),
                    ("includeRelay", Some("1".into())),
                    ("includeIPv6", Some("1".into())),
                ],
            )
            .await?;
        Ok(resources
            .into_iter()
            .filter(|r| {
                r.provides.split(',').any(|p| p.trim() == "server") && !r.client_identifier.trim().is_empty()
            })
            .filter_map(|r| {
                let server_token = r
                    .access_token
                    .clone()
                    .filter(|t| !t.trim().is_empty())
                    .or_else(|| r.owned.then(|| token.to_string()))?;
                let mut addresses: Vec<PlexAddress> = Vec::new();
                for address in r.connections.iter().flat_map(connection_addresses) {
                    if !addresses.iter().any(|a| a.uri == address.uri) {
                        addresses.push(address);
                    }
                }
                let name = if r.name.trim().is_empty() {
                    r.client_identifier.chars().take(8).collect()
                } else {
                    r.name.clone()
                };
                Some(PlexServer {
                    machine_id: r.client_identifier,
                    name,
                    owned: r.owned,
                    access_token: server_token,
                    addresses,
                    reach: PlexReach::Offline,
                    address: None,
                })
            })
            .collect())
    }

    /// The account's Plex Home users; just the account itself when it has no Plex Home.
    pub async fn home_users(&self, account: &PlexAccount) -> Result<Vec<PlexHomeUser>, ServerFailure> {
        let users = self
            .send_or_none::<HomeUsersWire>(
                "GET",
                &self.clients_base,
                HOME_USERS_PATH,
                Some(&account.token),
                &[],
                NO_HOME,
            )
            .await?
            .map(|wire| wire.users)
            .unwrap_or_default();
        let home: Vec<PlexHomeUser> = users
            .into_iter()
            .filter(|u| !u.uuid.trim().is_empty())
            .map(|u| PlexHomeUser {
                id: u.id.to_string(),
                uuid: u.uuid,
                name: if u.title.trim().is_empty() {
                    u.username.unwrap_or_default()
                } else {
                    u.title
                },
                has_pin: u.protected,
                admin: u.admin,
                restricted: u.restricted,
            })
            .collect();
        if home.is_empty() {
            return Ok(vec![PlexHomeUser {
                id: account.id.clone(),
                uuid: account.uuid.clone(),
                name: account.name.clone(),
                has_pin: false,
                admin: true,
                restricted: false,
            }]);
        }
        Ok(home)
    }

    /// `user`'s own account, or `None` when the PIN is wrong.
    pub async fn switch_user(
        &self,
        account: &PlexAccount,
        user: &PlexHomeUser,
        pin: Option<&str>,
    ) -> Result<Option<PlexAccount>, ServerFailure> {
        if user.uuid == account.uuid && !user.has_pin {
            return Ok(Some(account.clone()));
        }
        let path = format!("{HOME_USERS_PATH}/{}/switch", encode(&user.uuid));
        let pin = pin.map(str::trim).filter(|p| !p.is_empty()).map(str::to_string);
        let Some(reply) = self
            .send_or_none::<AccountWire>(
                "POST",
                &self.clients_base,
                &path,
                Some(&account.token),
                &[("pin", pin)],
                WRONG_PIN,
            )
            .await?
        else {
            return Ok(None);
        };
        let token = reply
            .auth_token
            .filter(|t| !t.trim().is_empty())
            .ok_or(ServerFailure::Failed)?;
        Ok(Some(PlexAccount {
            token,
            id: user.id.clone(),
            uuid: user.uuid.clone(),
            name: user.name.clone(),
        }))
    }

    /// `PlexProvider.machineId`: the server's own id at `address`; `None` when nothing that
    /// answers as Plex is there.
    pub async fn machine_id(&self, address: &str) -> Option<String> {
        let (_, body) = self
            .client
            .execute("GET", address, IDENTITY_PATH, None, &[], &[])
            .await
            .ok()?;
        serde_json::from_str::<ContainerReply>(&body)
            .ok()?
            .container
            .machine_identifier
            .filter(|id| !id.trim().is_empty())
    }

    /// Tries every address of `server` at once and keeps the best one that answers as that
    /// server: the internet address first, then the home network, then Plex Relay. Unencrypted
    /// addresses are only used on the home network.
    pub async fn reach(&self, server: &PlexServer) -> PlexServer {
        self.reach_with_timeout(
            server,
            |uri| {
                let this = self.clone();
                async move { this.machine_id(&uri).await }
            },
            REACH_TIMEOUT,
        )
        .await
    }

    pub async fn reach_with<F, Fut>(&self, server: &PlexServer, machine_id: F) -> PlexServer
    where
        F: Fn(String) -> Fut,
        Fut: std::future::Future<Output = Option<String>>,
    {
        self.reach_with_timeout(server, machine_id, REACH_TIMEOUT).await
    }

    async fn reach_with_timeout<F, Fut>(
        &self,
        server: &PlexServer,
        machine_id: F,
        timeout: Duration,
    ) -> PlexServer
    where
        F: Fn(String) -> Fut,
        Fut: std::future::Future<Output = Option<String>>,
    {
        let candidates: Vec<&PlexAddress> = server
            .addresses
            .iter()
            .filter(|a| a.uri.to_ascii_lowercase().starts_with("https://") || a.local)
            .collect();
        let probes = candidates.iter().map(|address| async {
            let _permit = self.probes.acquire().await.ok()?;
            let answer = tokio::time::timeout(timeout, machine_id(address.uri.clone()))
                .await
                .ok()
                .flatten();
            (answer.as_deref() == Some(server.machine_id.as_str())).then(|| (*address).clone())
        });
        let answered: Vec<PlexAddress> = futures::future::join_all(probes)
            .await
            .into_iter()
            .flatten()
            .collect();
        let best = answered
            .into_iter()
            .min_by_key(|a| (rank(a), !a.uri.to_ascii_lowercase().starts_with("https://")));
        let Some(best) = best else {
            return server.reached(PlexReach::Offline, None);
        };
        let reach = if best.relay {
            PlexReach::Relay
        } else if best.local {
            PlexReach::Local
        } else {
            PlexReach::Remote
        };
        server.reached(reach, Some(best.uri))
    }

    /// `PlexProvider.serverFor`: `server` as the Plex Home `user` sees it, with that user's own
    /// token; it keeps the address found for `owner`.
    pub async fn server_for(
        &self,
        user: &PlexAccount,
        owner: &PlexAccount,
        server: &PlexServer,
    ) -> Result<PlexServer, ServerFailure> {
        if user.uuid == owner.uuid {
            return Ok(server.clone());
        }
        self.servers(&user.token)
            .await?
            .into_iter()
            .find(|s| s.machine_id == server.machine_id)
            .map(|s| s.reached(server.reach, server.address.clone()))
            .ok_or(ServerFailure::Forbidden)
    }

    async fn send<T: for<'de> Deserialize<'de>>(
        &self,
        method: &str,
        base: &str,
        path: &str,
        token: Option<&str>,
        query: &[(&str, Option<String>)],
    ) -> Result<T, ServerFailure> {
        self.send_or_none(method, base, path, token, query, &[])
            .await?
            .ok_or(ServerFailure::Failed)
    }

    /// `None` when plex.tv answered with one of the `accepted` error statuses.
    async fn send_or_none<T: for<'de> Deserialize<'de>>(
        &self,
        method: &str,
        base: &str,
        path: &str,
        token: Option<&str>,
        query: &[(&str, Option<String>)],
        accepted: &[u16],
    ) -> Result<Option<T>, ServerFailure> {
        let (status, body) = self
            .client
            .execute(method, base, path, token, query, accepted)
            .await?;
        if accepted.contains(&status) {
            return Ok(None);
        }
        serde_json::from_str(&body)
            .map(Some)
            .map_err(|_| ServerFailure::Failed)
    }
}

#[cfg(test)]
#[path = "plex_account_extra_tests.rs"]
mod account_tests;

fn rank(address: &PlexAddress) -> u8 {
    if address.relay {
        2
    } else if address.local {
        1
    } else {
        0
    }
}

/// A connection as plex.tv lists it, plus the plain IP address for a home one: many routers
/// refuse to resolve the *.plex.direct names of home addresses (DNS rebinding protection).
fn connection_addresses(connection: &ConnectionWire) -> Vec<PlexAddress> {
    let mut out = Vec::new();
    let uri = connection.uri.trim_end_matches('/');
    if is_web_address(uri) {
        out.push(PlexAddress {
            uri: uri.to_string(),
            local: connection.local,
            relay: connection.relay,
        });
    }
    if connection.local && !connection.relay && !connection.address.trim().is_empty() && connection.port > 0 {
        let host = if connection.ipv6 || connection.address.contains(':') {
            format!("[{}]", connection.address)
        } else {
            connection.address.clone()
        };
        let plain = format!("http://{host}:{}", connection.port);
        if is_web_address(&plain) {
            out.push(PlexAddress {
                uri: plain,
                local: true,
                relay: false,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client() -> PlexAccountClient {
        PlexAccountClient::new(PlexClient::new(
            HttpClient::new(nuvio_net::NetConfig::default()).unwrap(),
            "cid-1".into(),
            "1.2.3",
        ))
    }

    #[test]
    fn auth_page_carries_client_code_and_product() {
        let pin = PlexPin {
            id: 7,
            code: "abc def".into(),
            expires_at_ms: 0,
            strong: true,
        };
        assert_eq!(
            client().auth_page(&pin),
            "https://app.plex.tv/auth#?clientID=cid-1&code=abc%20def&context%5Bdevice%5D%5Bproduct%5D=Nuvio"
        );
    }

    #[test]
    fn home_connections_add_the_plain_ip_address() {
        let wire = ConnectionWire {
            address: "192.168.1.5".into(),
            port: 32400,
            uri: "https://192-168-1-5.abc.plex.direct:32400/".into(),
            local: true,
            relay: false,
            ipv6: false,
        };
        let list = connection_addresses(&wire);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].uri, "https://192-168-1-5.abc.plex.direct:32400");
        assert_eq!(list[1].uri, "http://192.168.1.5:32400");
        let relay = ConnectionWire { relay: true, ..wire };
        assert_eq!(connection_addresses(&relay).len(), 1);
    }

    #[test]
    fn build_url_appends_path_and_skips_null_query_values() {
        assert_eq!(
            build_url(
                "https://clients.plex.tv",
                "/api/v2/home/users/u%201/switch",
                &[("pin", None)]
            )
            .as_deref(),
            Some("https://clients.plex.tv/api/v2/home/users/u%201/switch")
        );
        assert_eq!(
            build_url(
                "https://plex.tv",
                "/api/v2/pins",
                &[("strong", Some("true".into()))]
            )
            .as_deref(),
            Some("https://plex.tv/api/v2/pins?strong=true")
        );
    }

    #[test]
    fn reach_order_prefers_internet_then_home_then_relay() {
        let a = |uri: &str, local, relay| PlexAddress {
            uri: uri.into(),
            local,
            relay,
        };
        let list = [
            a("https://relay", false, true),
            a("http://192.168.1.5:32400", true, false),
            a("https://remote", false, false),
        ];
        let best = list
            .iter()
            .min_by_key(|x| (rank(x), !x.uri.starts_with("https://")))
            .unwrap();
        assert_eq!(best.uri, "https://remote");
    }
}
