use super::{Data, Result, err, now};
use nuvio_net::{HttpClient, NetConfig};
use nuvio_trackers::trakt::{TraktAuthState, TraktClient, TraktCommentsPage, TraktCredentials};

const ENABLED: &str = "trakt_comments_enabled";
const AUTH_STATE: &str = "trakt_auth_state";

fn configured_client() -> Option<TraktClient> {
    let configured = std::env::var("TRAKT_CLIENT_ID")
        .ok()
        .or_else(|| option_env!("TRAKT_CLIENT_ID").map(str::to_owned))?;
    let client_id = configured.trim();
    if client_id.is_empty() {
        return None;
    }
    Some(TraktClient::new(TraktCredentials {
        client_id: client_id.into(),
        // Reading comments with an already-authorized access token uses no client secret.
        client_secret: String::new(),
    }))
}

/// Never interpolate an addon-supplied arbitrary string into a credentialed request path.
/// Only recognized IMDb / TMDB identifiers can leave the selected profile.
pub(crate) fn target(id: &str) -> Option<String> {
    let parts: Vec<_> = id.split(':').take(6).collect();
    if let Some(imdb) = parts.iter().copied().find(|p| {
        p.len() <= 20
            && p.strip_prefix("tt")
                .is_some_and(|s| s.len() >= 5 && s.bytes().all(|b| b.is_ascii_digit()))
    }) {
        return Some(imdb.into());
    }
    parts.windows(2).find_map(|p| {
        if p[0].eq_ignore_ascii_case("tmdb") && p[1].bytes().all(|b| b.is_ascii_digit()) {
            p[1].parse::<i64>()
                .ok()
                .filter(|n| *n > 0)
                .map(|n| format!("tmdb:{n}"))
        } else {
            None
        }
    })
}

impl Data {
    pub(crate) fn comments_enabled(&self) -> Result<bool> {
        Ok(self.preference(ENABLED)?.as_deref() != Some("false"))
    }

    /// Whether the page of this title has comments to load.
    pub(crate) fn offers_comments(&self, kind: &str, id: &str) -> bool {
        matches!(
            kind.to_ascii_lowercase().as_str(),
            "movie" | "series" | "show" | "tv"
        ) && target(id).is_some()
            && configured_client().is_some()
            && self.comments_enabled().unwrap_or(false)
            && self
                .saved_tracking_status()
                .is_ok_and(|connected| connected.trakt)
    }

    pub(crate) async fn trakt_comments(&self, kind: &str, id: &str, page: u32) -> Result<TraktCommentsPage> {
        self.load_trakt_comments(kind, id, page, configured_client())
            .await
    }

    async fn load_trakt_comments(
        &self,
        kind: &str,
        id: &str,
        page: u32,
        client: Option<TraktClient>,
    ) -> Result<TraktCommentsPage> {
        if !self.comments_enabled()? {
            return Err("Trakt comments are disabled for this profile.".into());
        }
        let kind = match kind.to_ascii_lowercase().as_str() {
            "movie" => "movie",
            "series" | "show" | "tv" => "series",
            _ => return Err("Trakt comments are unavailable for this title.".into()),
        };
        let id = target(id).ok_or("Trakt comments are unavailable for this title.")?;
        let read_auth = || -> Result<TraktAuthState> {
            self.preference(AUTH_STATE)?
                .and_then(|value| serde_json::from_str::<TraktAuthState>(&value).ok())
                .filter(TraktAuthState::is_authenticated)
                .ok_or_else(|| "Connect Trakt for this profile to view comments.".into())
        };
        let auth = read_auth()?;
        let token = auth
            .access_token
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or("Connect Trakt for this profile to view comments.")?;
        if auth
            .created_at
            .zip(auth.expires_in)
            .is_none_or(|(start, ttl)| start.saturating_add(ttl) <= now() / 1000)
        {
            return Err("The Trakt session has expired. Reconnect Trakt to view comments.".into());
        }
        let client = client.ok_or("This build is not configured for Trakt comments.")?;
        // Never follow redirects with authenticated provider traffic. The production provider is
        // fixed by the shared client; only this module's test supplies a loopback base.
        let http = HttpClient::api(NetConfig::default()).map_err(err)?;
        let result = client
            .without_shared_comments_cache()
            .fetch_comments_page(&http, token, kind, &id, page, false)
            .await;
        if !self.comments_enabled()? || read_auth()? != auth {
            return Err("The Trakt connection for this profile changed.".into());
        }
        result.map_err(|_| "Could not load Trakt comments. Check your connection and try again.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::Arc,
        time::Duration,
    };

    #[test]
    fn exact_identifiers_only_leave_the_profile() {
        assert_eq!(target("tt9900999"), Some("tt9900999".into()));
        assert_eq!(target("provider:tt9900999:1:2"), Some("tt9900999".into()));
        assert_eq!(target("tmdb:123"), Some("tmdb:123".into()));
        for invalid in [
            "tt123456/other",
            "tt123456?q=x",
            "https://a/123",
            "addon:123",
            "tmdb:0",
            "tmdb:011/",
        ] {
            assert!(target(invalid).is_none());
        }
    }

    #[tokio::test]
    async fn comments_require_the_selected_connection_and_read_only_from_an_isolated_provider() {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let connected = Data::new(db.clone(), 1, 1).unwrap();
        let other = Data::new(db, 2, 1).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let client = TraktClient::with_base_url(
            base,
            TraktCredentials {
                client_id: "fixture-client".into(),
                client_secret: String::new(),
            },
        );
        let saved = serde_json::json!({"accessToken":"fixture-token","refreshToken":"fixture-refresh",
            "createdAt":now()/1000,"expiresIn":3600})
        .to_string();
        connected.put_preference(AUTH_STATE, Some(&saved)).unwrap();
        let load = |data: Data, client: TraktClient| async move {
            data.load_trakt_comments("movie", "tt9900947", 1, Some(client))
                .await
        };
        assert!(
            load(other, client.clone())
                .await
                .unwrap_err()
                .contains("Connect Trakt")
        );
        connected.put_preference(ENABLED, Some("false")).unwrap();
        assert!(
            load(connected.clone(), client.clone())
                .await
                .unwrap_err()
                .contains("disabled")
        );
        connected.put_preference(ENABLED, Some("true")).unwrap();
        let wire = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            let start = std::time::Instant::now();
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && start.elapsed() < Duration::from_secs(5) =>
                    {
                        std::thread::sleep(Duration::from_millis(10))
                    }
                    Err(e) => panic!("isolated comments request: {e}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut wire = Vec::new();
            while !wire.ends_with(b"\r\n\r\n") && wire.len() < 16_384 {
                let mut byte = [0];
                socket.read_exact(&mut byte).unwrap();
                wire.push(byte[0]);
            }
            let request = String::from_utf8(wire).unwrap();
            assert!(request.starts_with("GET /movies/tt9900947/comments/likes?page=1&limit=100 HTTP/"));
            assert!(
                request
                    .to_ascii_lowercase()
                    .contains("authorization: bearer fixture-token")
            );
            let body = r#"[{"id":91,"comment":"Plain public comment","user":{"name":"Fixture Reader"}},{"id":92,"comment":"Before [spoiler]SECRET ENDING[/spoiler]","review":true}]"#;
            write!(socket,"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nX-Pagination-Page-Count: 2\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        });
        let result = load(connected, client).await.unwrap();
        wire.join().unwrap();
        assert_eq!(result.page_count, 2);
        assert_eq!(result.items[0].author_display_name, "Fixture Reader");
        assert!(!result.items[0].has_spoiler_content);
        assert!(result.items[1].has_spoiler_content);
    }
}
