use super::{Accounts, AuthError, Client, Database, Deserialize, Duration, Policy, Serialize, Url};
use nuvio_core::ui_text;

#[derive(Clone, Deserialize, Serialize)]
pub struct Server {
    #[serde(skip)]
    fallback: Option<String>,
    backend_url: String,
    publishable_key: String,
    #[serde(default)]
    tv_login: bool,
    /// `ServerCapabilities.watch_party` (`ServerDiscovery.kt:46`); default false.
    #[serde(default)]
    watch_party: bool,
}

#[derive(Deserialize)]
struct Document {
    version: u32,
    service: String,
    self_hosted: bool,
    capabilities: Capabilities,
    backend_url: String,
    publishable_key: String,
}

#[derive(Deserialize)]
struct Capabilities {
    email_password_auth: bool,
    #[serde(default)]
    tv_login: bool,
    #[serde(default)]
    watch_party: bool,
}

fn endpoint(input: &str) -> Result<Url, &'static str> {
    const INVALID: &str = "Enter a valid HTTP or HTTPS Backend URL.";
    let url = Url::parse(input).map_err(|_| INVALID)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(INVALID);
    }
    Ok(url)
}

impl Server {
    pub fn official(backend_url: String, publishable_key: String) -> Self {
        // A Kovelyx server has neither the television sign-in nor the watch party.
        let nuvio = publishable_key != super::kovelyx::KEY;
        Self {
            fallback: None,
            backend_url,
            publishable_key,
            tv_login: nuvio,
            watch_party: nuvio,
        }
    }

    pub fn with_fallback(mut self, value: &str) -> Result<Self, AuthError> {
        if value.trim().is_empty() {
            return Ok(self);
        }
        let primary = endpoint(self.url()).map_err(|_| AuthError::Configuration)?;
        let alternate = endpoint(value.trim()).map_err(|_| AuthError::Configuration)?;
        if alternate.query().is_some()
            || alternate.fragment().is_some()
            || (primary.scheme() == "https" && alternate.scheme() != "https")
        {
            return Err(AuthError::Configuration);
        }
        let base = alternate.as_str().trim_end_matches('/');
        if !base.eq_ignore_ascii_case(primary.as_str().trim_end_matches('/')) {
            self.fallback = Some(base.to_owned());
        }
        Ok(self)
    }

    pub fn url(&self) -> &str {
        &self.backend_url
    }

    pub fn publishable_key(&self) -> &str {
        &self.publishable_key
    }

    pub fn supports_link(&self) -> bool {
        self.tv_login
    }

    /// `ServerCapabilities.watch_party` (`ServerConfiguration.kt:11,58`).
    pub fn supports_watch_party(&self) -> bool {
        self.watch_party
    }

    pub fn open(&self, root: &std::path::Path) -> Result<Accounts, AuthError> {
        let mut accounts = Accounts::open(root, self.url(), &self.publishable_key)?;
        accounts.client.fallback.clone_from(&self.fallback);
        accounts.watch_party_supported = self.supports_watch_party();
        Ok(accounts)
    }

    pub fn open_with_protection(
        &self,
        root: &std::path::Path,
        protection: nuvio_storage::secrets::SecretProtection,
    ) -> Result<Accounts, AuthError> {
        let mut accounts =
            Accounts::open_with_protection(root, self.url(), self.publishable_key(), protection)?;
        accounts.client.fallback.clone_from(&self.fallback);
        accounts.watch_party_supported = self.supports_watch_party();
        Ok(accounts)
    }

    fn check_custom(&self, url: &Url, active_custom: bool) -> Result<(), String> {
        let official = endpoint(self.url()).map_err(|_| ui_text::marker("server_error_invalid_url"))?;
        if (url.host() == official.host() && url.port_or_known_default() == official.port_or_known_default())
            || (url.host_str() == Some("api.nuvio.tv") && url.port_or_known_default() == Some(443))
        {
            // `server_error_official_available` / `server_error_official_active`.
            return Err(ui_text::marker(if active_custom {
                "server_error_official_available"
            } else {
                "server_error_official_active"
            }));
        }
        Ok(())
    }

    /// `ServerDiscovery.discover`; errors are `ui_text` markers of the `server_error_*`
    /// resources (`ServerDiscoveryError.message`).
    pub async fn discover(&self, input: &str, version: &str, active_custom: bool) -> Result<Self, String> {
        let invalid_url = || ui_text::marker("server_error_invalid_url");
        let invalid_document = || ui_text::marker("server_error_invalid_document");
        let missing_configuration = || ui_text::marker("server_error_missing_configuration");
        let input = input.trim();
        let mut url = if input.contains("://") {
            endpoint(input).map_err(|_| invalid_url())?
        } else {
            endpoint(&format!("https://{input}")).map_err(|_| invalid_url())?
        };
        self.check_custom(&url, active_custom)?;
        url.set_query(None);
        url.set_fragment(None);
        let suffix = "/.well-known/nuvio";
        let path = url.path().trim_end_matches('/');
        url.set_path(&format!(
            "{}{suffix}",
            path.strip_suffix(suffix).unwrap_or(path).trim_end_matches('/')
        ));
        let secure_discovery = url.scheme() == "https";
        let unavailable = || ui_text::marker("server_error_connection");
        let mut response = Client::builder()
            .redirect(Policy::limited(10))
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|_| unavailable())?
            .get(url.clone())
            .header("Accept", "application/json")
            .header("User-Agent", format!("Mobile/{version}"))
            .send()
            .await
            .map_err(|_| unavailable())?;
        if !response.status().is_success() {
            return Err(ui_text::marker_with(
                "server_error_http",
                &[&response.status().as_u16().to_string()],
            ));
        }
        if secure_discovery && response.url().scheme() != "https" {
            return Err(unavailable());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
            if bytes.len() + chunk.len() > 65536 {
                return Err(ui_text::marker("server_error_response_too_large"));
            }
            bytes.extend_from_slice(&chunk);
        }
        let doc: Document = serde_json::from_slice(&bytes).map_err(|_| invalid_document())?;
        if doc.version != 1 {
            return Err(ui_text::marker("server_error_version"));
        }
        if !doc.service.eq_ignore_ascii_case("nuvio") {
            return Err(ui_text::marker("server_error_service"));
        }
        if !doc.self_hosted {
            return Err(ui_text::marker("server_error_not_self_hosted"));
        }
        let backend = endpoint(doc.backend_url.trim()).map_err(|_| missing_configuration())?;
        let key = doc.publishable_key.trim();
        if backend.query().is_some()
            || backend.fragment().is_some()
            || key.is_empty()
            || reqwest::header::HeaderValue::from_str(key).is_err()
        {
            return Err(missing_configuration());
        }
        if !doc.capabilities.email_password_auth {
            return Err(ui_text::marker("server_error_auth"));
        }
        Ok(Self {
            fallback: None,
            backend_url: backend.as_str().trim_end_matches('/').into(),
            publishable_key: key.into(),
            tv_login: doc.capabilities.tv_login,
            watch_party: doc.capabilities.watch_party,
        })
    }
}

impl Accounts {
    /// Whether the account is only read here (`kovelyx.rs`). What the account does not hold was
    /// then never sent to it, and is not a removal made elsewhere.
    pub fn only_read(&self) -> bool {
        self.api_key == super::kovelyx::KEY
    }

    /// Origin and public application key for the in-process Watch Party transport.
    /// No bearer/refresh token is returned. Discovery must explicitly advertise support.
    pub fn watch_party_endpoint(&self) -> Option<(&str, &str)> {
        self.watch_party_supported.then_some((&self.base, &self.api_key))
    }

    /// [`Self::switch`] while something may still hold these accounts: they stay signed out, and
    /// the new ones take their place.
    pub async fn switched(
        &self,
        server: &Server,
        preferences: &Database,
        custom: bool,
    ) -> Result<Self, AuthError> {
        if self.state.lock().await.saved.active() {
            return Err(AuthError::ActiveSession);
        }
        let mut next = Self::new(server.url(), &server.publishable_key, self.database.same_handle())?;
        let value = serde_json::to_string(&custom.then_some(server)).map_err(|_| AuthError::Storage)?;
        preferences
            .set_setting("custom_server", &value)
            .map_err(|_| AuthError::Storage)?;
        if !custom {
            next.client.fallback.clone_from(&server.fallback);
        }
        next.watch_party_supported = server.supports_watch_party();
        next.configure_device_link(server.supports_link(), custom);
        next._lock.clone_from(&self._lock);
        Ok(next)
    }

    pub fn switch(&mut self, server: &Server, preferences: &Database, custom: bool) -> Result<(), AuthError> {
        if self.state.get_mut().saved.active() {
            return Err(AuthError::ActiveSession);
        }
        let next = Self::new(
            server.url(),
            &server.publishable_key,
            self.database.session_handle(),
        )?;
        let value = serde_json::to_string(&custom.then_some(server)).map_err(|_| AuthError::Storage)?;
        preferences
            .set_setting("custom_server", &value)
            .map_err(|_| AuthError::Storage)?;
        self.client = next.client;
        if !custom {
            self.client.fallback.clone_from(&server.fallback);
        }
        self.base = next.base;
        self.api_key = next.api_key;
        self.watch_party_supported = server.supports_watch_party();
        self.configure_device_link(server.supports_link(), custom);
        self.vault = next.vault;
        self.state = next.state;
        self.profiles = next.profiles;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_process_transport_follows_selected_server_capability() {
        let temp = tempfile::tempdir().unwrap();
        let official = Server::official("https://official.invalid".into(), "fixture".into());
        let custom: Server = serde_json::from_value(serde_json::json!({
            "backend_url": "https://custom.invalid",
            "publishable_key": "custom"
        }))
        .unwrap();
        let preferences = Database::open(&temp.path().join("preferences.db")).unwrap();
        let mut accounts = official.open(temp.path()).unwrap();
        assert_eq!(
            accounts.watch_party_endpoint(),
            Some(("https://official.invalid", "fixture"))
        );
        accounts.switch(&custom, &preferences, true).unwrap();
        assert_eq!(accounts.watch_party_endpoint(), None);
        accounts.switch(&official, &preferences, false).unwrap();
        assert_eq!(
            accounts.watch_party_endpoint(),
            Some(("https://official.invalid", "fixture"))
        );
    }

    #[test]
    fn watch_party_capability_defaults_false_and_official_server_advertises_it() {
        let official = Server::official("https://official.invalid".into(), "public".into());
        assert!(official.supports_watch_party());
        let legacy: Server = serde_json::from_value(serde_json::json!({
            "backend_url": "https://custom.invalid",
            "publishable_key": "fixture"
        }))
        .unwrap();
        assert!(!legacy.supports_watch_party());
        let doc: Document = serde_json::from_value(serde_json::json!({
            "version": 1,
            "service": "NUVIO",
            "self_hosted": true,
            "capabilities": { "email_password_auth": true, "watch_party": true },
            "backend_url": "https://custom.invalid",
            "publishable_key": "fixture"
        }))
        .unwrap();
        assert!(doc.capabilities.watch_party);
        let legacy_doc: Document = serde_json::from_value(serde_json::json!({
            "version": 1,
            "service": "NUVIO",
            "self_hosted": true,
            "capabilities": { "email_password_auth": true },
            "backend_url": "https://custom.invalid",
            "publishable_key": "fixture"
        }))
        .unwrap();
        assert!(!legacy_doc.capabilities.watch_party);
    }
}
