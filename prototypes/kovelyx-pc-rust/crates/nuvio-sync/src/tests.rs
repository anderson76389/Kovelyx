use super::*;
use serde_json::json;
use wiremock::matchers::{body_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(Default)]
struct MemoryVault(std::sync::Mutex<Option<String>>);

impl Vault for MemoryVault {
    fn read(&self) -> Result<Option<String>, AuthError> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn write(&self, token: &str) -> Result<(), AuthError> {
        *self.0.lock().unwrap() = Some(token.into());
        Ok(())
    }
    fn clear(&self) -> Result<(), AuthError> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

fn accounts(server: &MockServer) -> Accounts {
    account_with_key(server, "test-key")
}

pub(crate) fn account_with_key(server: &MockServer, key: &str) -> Accounts {
    let mut accounts = Accounts::new(&server.uri(), key, Database::open_in_memory().unwrap()).unwrap();
    accounts.vault = Arc::new(MemoryVault::default());
    accounts
}

fn device() -> Device {
    Device::current(&nuvio_storage::Database::open_in_memory().unwrap(), "1.2.3").unwrap()
}

fn session(refresh: &str, anonymous: bool) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "user": { "id": "account", "is_anonymous": anonymous },
        "access_token": "test-access", "refresh_token": refresh
    }))
}

async fn login(server: &MockServer, accounts: &Accounts, anonymous: bool) {
    Mock::given(method("POST"))
        .and(path("/auth/v1/token"))
        .and(header("apikey", "test-key"))
        .and(query_param("grant_type", "password"))
        .and(body_json(
            json!({"email":"test@example.invalid", "password":"fixture"}),
        ))
        .respond_with(session("first", anonymous))
        .expect(1)
        .mount(server)
        .await;
    let user = accounts.sign_in("test@example.invalid", "fixture").await.unwrap();
    assert_eq!(user.id, "account");
}

async fn mock_link(server: &MockServer, verification: &str) {
    Mock::given(method("POST"))
        .and(path("/rest/v1/rpc/start_device_login_session"))
        .and(header("apikey", "test-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "device_code":"private-code", "user_code":"abc defg", "verification_uri_complete":verification,
            "poll_interval_seconds": 1
        }])))
        .expect(1)
        .mount(server)
        .await;
}

#[tokio::test]
async fn link_binds_nonce_and_only_commits_after_approval() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    mock_link(&server, &format!("{}/link?code=abcdef", server.uri())).await;
    Mock::given(path("/rest/v1/rpc/poll_tv_login_session"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{"status":" Approved "}])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/functions/v1/tv-logins-exchange"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"access_token":"access","refresh_token":"refresh","expires_in":3600})),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/auth/v1/user"))
        .and(header("authorization", "Bearer access"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id":"linked"})))
        .mount(&server)
        .await;
    let events = std::sync::Mutex::new(Vec::new());
    let grant = accounts
        .device_link(true)
        .unwrap()
        .run(|event| {
            events.lock().unwrap().push(json!(event));
            Ok(())
        })
        .await
        .unwrap();
    let events = events.into_inner().unwrap();
    assert_eq!(
        events[0],
        json!({"phase":"waiting","code":"ABC-DEF","url":format!("{}/link?code=abcdef",server.uri())})
    );
    assert_eq!(events[1], json!({"phase":"completing"}));
    assert!(accounts.current_user().await.is_none());
    let requests = server.received_requests().await.unwrap();
    let start = requests[0].body_json::<serde_json::Value>().unwrap();
    let nonce = &start["p_device_nonce"];
    assert!(uuid::Uuid::parse_str(nonce.as_str().unwrap()).is_ok());
    assert_eq!(start["p_device_type"], "mobile");
    assert_eq!(start["p_redirect_base_url"], format!("{}/link", server.uri()));
    assert_eq!(
        requests[1].body_json::<serde_json::Value>().unwrap(),
        json!({"p_code":"private-code","p_device_nonce":nonce})
    );
    assert_eq!(
        requests[2].body_json::<serde_json::Value>().unwrap(),
        json!({"code":"private-code","device_nonce":nonce})
    );
    accounts.accept_link(grant).await.unwrap();
    assert_eq!(accounts.current_user().await.unwrap().id, "linked");
    assert_eq!(accounts.vault.read().unwrap().as_deref(), Some("refresh"));
}

#[tokio::test]
async fn link_rejects_foreign_verification_origins_before_display() {
    let server = MockServer::start().await;
    mock_link(&server, "https://unrelated.invalid/link").await;
    let accounts = accounts(&server);
    assert!(matches!(
        accounts.device_link(false).unwrap().run(|_| panic!()).await,
        Err(AuthError::InvalidResponse)
    ));
    assert!(accounts.vault.read().unwrap().is_none());
}

#[tokio::test]
async fn dropping_a_waiting_link_stops_before_poll_and_never_authenticates() {
    let server = MockServer::start().await;
    mock_link(&server, "https://nuvio.tv/link").await;
    let accounts = accounts(&server);
    let link = accounts.device_link(false).unwrap();
    let waiting = tokio::sync::Notify::new();
    tokio::select! {
        _ = waiting.notified() => (),
        _ = link.run(|_| { waiting.notify_one(); Ok(()) }) => panic!(),
    }
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    assert!(accounts.current_user().await.is_none());
    assert!(accounts.vault.read().unwrap().is_none());
}

#[tokio::test]
async fn custom_discovery_requires_trust_and_preserves_selection_until_reset() {
    let server = MockServer::start().await;
    let official = Server::official("https://official.invalid".into(), "public".into());
    Mock::given(method("GET")).and(path("/base/.well-known/nuvio")).and(header("accept","application/json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "version":1,"service":"NUVIO","self_hosted":true,"backend_url":server.uri(),"publishable_key":"fixture",
            "capabilities":{"email_password_auth":true}
        }))).mount(&server).await;
    let preferences = Database::open_in_memory().unwrap();
    let custom = official
        .discover(
            &format!("{}/base/.well-known/nuvio/?ignore=1", server.uri()),
            "1",
            false,
        )
        .await
        .unwrap();
    assert!(!custom.supports_link());
    assert!(preferences.get_setting("custom_server").unwrap().is_none());
    let dir = tempfile::tempdir().unwrap();
    let mut accounts = official.open(dir.path()).unwrap();
    accounts.switch(&custom, &preferences, true).unwrap();
    drop(accounts);
    let saved: Server =
        serde_json::from_str(&preferences.get_setting("custom_server").unwrap().unwrap()).unwrap();
    let mut accounts = saved.open(dir.path()).unwrap();
    assert_eq!(accounts.base, server.uri());
    accounts.switch(&official, &preferences, false).unwrap();
    assert_eq!(preferences.get_setting("custom_server").unwrap().unwrap(), "null");
    accounts.sign_in_anonymously().await.unwrap();
    assert_eq!(
        accounts.switch(&custom, &preferences, true),
        Err(AuthError::ActiveSession)
    );
    assert_eq!(accounts.base, official.url());
}

#[tokio::test]
async fn discovery_rejects_unsafe_urls_oversize_and_invalid_capabilities() {
    let official = Server::official("https://official.invalid".into(), "public".into());
    for input in [
        "https://api.nuvio.tv",
        "ftp://example.invalid",
        "https://user@example.invalid",
    ] {
        assert!(official.discover(input, "1", false).await.is_err());
    }
    let server = MockServer::start().await;
    Mock::given(path("/large/.well-known/nuvio"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0; 65537]))
        .mount(&server)
        .await;
    assert!(
        official
            .discover(&format!("{}/large", server.uri()), "1", false)
            .await
            .err()
            .unwrap()
            .contains("server_error_response_too_large")
    );
    Mock::given(path("/.well-known/nuvio")).respond_with(ResponseTemplate::new(200).set_body_json(json!({
        "version":1,"service":"nuvio","self_hosted":true,"backend_url":server.uri(),"publishable_key":"fixture",
        "capabilities":{"email_password_auth":false}
    }))).mount(&server).await;
    assert!(
        official
            .discover(&server.uri(), "1", false)
            .await
            .err()
            .unwrap()
            .contains("server_error_auth")
    );
}

#[tokio::test]
async fn signup_waits_for_confirmation_or_activates_a_returned_session() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    let signup = || {
        Mock::given(method("POST"))
            .and(path("/auth/v1/signup"))
            .and(header("apikey", "test-key"))
            .and(body_json(
                json!({"email":"test@example.invalid", "password":"fixture"}),
            ))
    };
    signup()
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id":"account"})))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(
        accounts.sign_up("test@example.invalid", "fixture").await.unwrap(),
        None
    );
    assert!(accounts.vault.read().unwrap().is_none());
    signup()
        .respond_with(session("created", false))
        .expect(1)
        .mount(&server)
        .await;
    let user = accounts
        .sign_up("test@example.invalid", "fixture")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(accounts.current_user().await, Some(user));
    assert_eq!(accounts.vault.read().unwrap().as_deref(), Some("created"));
}

#[tokio::test]
async fn restart_preserves_history_on_outage_and_validates_rotated_session_at_fallback() {
    let primary = MockServer::start().await;
    let alternate = MockServer::start().await;
    let root = tempfile::tempdir().unwrap();
    let server = Server::official(primary.uri(), "test-key".into())
        .with_fallback(&format!("{}/gateway/", alternate.uri()))
        .unwrap();
    let mut first = server.open(root.path()).unwrap();
    first.vault = Arc::new(MemoryVault::default());
    login(&primary, &first, false).await;
    first.database.add_search_query(2, "fixture", 1).unwrap();
    let vault = first.vault.clone();
    drop(first);
    let mut restored = server.open(root.path()).unwrap();
    restored.vault = vault;
    let refresh = || {
        Mock::given(method("POST"))
            .and(query_param("grant_type", "refresh_token"))
            .and(body_json(json!({"refresh_token":"first"})))
    };
    refresh()
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .expect(1)
        .mount(&primary)
        .await;
    assert_eq!(restored.refresh_if_due().await, Err(AuthError::Rejected(503)));
    assert!(alternate.received_requests().await.unwrap().is_empty());
    assert_eq!(
        restored.current_user().await,
        Some(User {
            id: "account".into(),
            email: None,
            is_anonymous: false,
        })
    );
    assert!(!restored.signed_out_notice().await);
    assert_eq!(restored.vault.read().unwrap().as_deref(), Some("first"));
    refresh()
        .respond_with(session("rotated", false))
        .expect(1)
        .mount(&primary)
        .await;
    Mock::given(path("/auth/v1/user"))
        .respond_with(ResponseTemplate::new(524))
        .expect(1)
        .mount(&primary)
        .await;
    Mock::given(method("GET"))
        .and(path("/gateway/auth/v1/user"))
        .and(header("apikey", "test-key"))
        .and(header("authorization", "Bearer test-access"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id":"account"})))
        .expect(1)
        .mount(&alternate)
        .await;
    assert_eq!(restored.refresh_if_due().await.unwrap().unwrap().id, "account");
    assert!(restored.state.lock().await.validated);
    assert_eq!(restored.vault.read().unwrap().as_deref(), Some("rotated"));
    assert_eq!(restored.database.search_history(2).unwrap(), ["fixture"]);
    assert_eq!(restored.base, primary.uri());
    assert_eq!(alternate.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn offline_restored_session_keeps_cached_user_and_profiles() {
    let root = tempfile::tempdir().unwrap();
    let uri = "http://127.0.0.1:1".to_string();
    {
        let database = Database::open(&root.path().join("account.db")).unwrap();
        let session = serde_json::to_string(&crate::lifecycle::SavedSession::Remote {
            endpoint: uri.clone(),
            id: "account".into(),
            email: Some("offline@example.invalid".into()),
        })
        .unwrap();
        database.replace_session(&session, true).unwrap();
        database
            .set_setting(
                "profiles",
                &json!({
                    "userId": "account",
                    "activeProfileIndex": 1,
                    "hasEverSelectedProfile": false,
                    "rememberLastProfileEnabled": false,
                    "profiles": [{
                        "userId": "account",
                        "profileIndex": 1,
                        "name": "Offline",
                        "avatarColorHex": "#1E88E5"
                    }]
                })
                .to_string(),
            )
            .unwrap();
    }
    let mut restored = Accounts::open(root.path(), &uri, "test-key").unwrap();
    let vault = Arc::new(MemoryVault::default());
    vault.write("first").unwrap();
    restored.vault = vault;
    assert_eq!(restored.refresh_if_due().await, Err(AuthError::Transport));
    let cached = restored.current_user().await.expect("cached remote user");
    assert_eq!(cached.id, "account");
    assert_eq!(cached.email.as_deref(), Some("offline@example.invalid"));
    assert!(!restored.signed_out_notice().await);
    assert_eq!(restored.vault.read().unwrap().as_deref(), Some("first"));
    assert!(restored.with_account_data(&cached, |_| ()).await.is_ok());
    let profiles = restored.profile_state().await.unwrap();
    assert_eq!(profiles.profiles.len(), 1);
    assert_eq!(profiles.profiles[0].name, "Offline");
}

#[tokio::test]
async fn invalid_refresh_on_startup_signs_out_cached_session() {
    let server = MockServer::start().await;
    let root = tempfile::tempdir().unwrap();
    let uri = server.uri();
    let mut first = Accounts::open(root.path(), &uri, "test-key").unwrap();
    first.vault = Arc::new(MemoryVault::default());
    login(&server, &first, false).await;
    let vault = first.vault.clone();
    drop(first);
    Mock::given(method("POST"))
        .and(path("/auth/v1/token"))
        .and(query_param("grant_type", "refresh_token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"message": "Invalid Refresh Token"})))
        .expect(1)
        .mount(&server)
        .await;
    let mut restored = Accounts::open(root.path(), &uri, "test-key").unwrap();
    restored.vault = vault;
    assert_eq!(restored.refresh_if_due().await, Err(AuthError::Expired));
    assert!(restored.current_user().await.is_none());
    assert!(restored.signed_out_notice().await);
    assert_eq!(restored.vault.read().unwrap(), None);
}

#[tokio::test]
async fn refresh_failure_keeps_authenticated_state() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    login(&server, &accounts, false).await;
    Mock::given(method("POST"))
        .and(path("/auth/v1/token"))
        .and(query_param("grant_type", "refresh_token"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(accounts.refresh().await, Err(AuthError::Rejected(503)));
    assert_eq!(accounts.current_user().await.unwrap().id, "account");
    assert_eq!(accounts.vault.read().unwrap().as_deref(), Some("first"));
    assert!(!accounts.signed_out_notice().await);
}

#[tokio::test]
async fn rate_limits_and_credentials_stay_on_primary() {
    let primary = MockServer::start().await;
    let alternate = MockServer::start().await;
    let mut accounts = accounts(&primary);
    accounts.client.fallback = Some(alternate.uri());
    for status in [429, 503] {
        let _guard = Mock::given(path("/auth/v1/user"))
            .respond_with(ResponseTemplate::new(status).insert_header("Retry-After", "0"))
            .expect(2)
            .mount_as_scoped(&primary)
            .await;
        let result = accounts
            .client
            .user(&accounts.base, "test-key", "fixture")
            .await
            .unwrap();
        assert_eq!(result.status().as_u16(), status);
    }
    Mock::given(path("/auth/v1/user"))
        .respond_with(ResponseTemplate::new(401))
        .expect(1)
        .mount(&primary)
        .await;
    assert_eq!(
        accounts
            .client
            .user(&accounts.base, "test-key", "fixture")
            .await
            .unwrap()
            .status(),
        401
    );
    Mock::given(path("/auth/v1/token"))
        .respond_with(ResponseTemplate::new(502))
        .expect(1)
        .mount(&primary)
        .await;
    assert_eq!(
        accounts.sign_in("user@example.invalid", "fixture").await,
        Err(AuthError::Rejected(502))
    );
    assert!(alternate.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn custom_switch_drops_official_fallback_and_cooldown() {
    let primary = MockServer::start().await;
    let alternate = MockServer::start().await;
    let custom = MockServer::start().await;
    let official = Server::official(primary.uri(), "fixture".into())
        .with_fallback(&alternate.uri())
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut accounts = official.open(dir.path()).unwrap();
    let preferences = Database::open_in_memory().unwrap();
    Mock::given(path("/auth/v1/user"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "0"))
        .expect(2)
        .mount(&primary)
        .await;
    let first = accounts
        .client
        .user(&accounts.base, "fixture", "fixture")
        .await
        .unwrap();
    assert_eq!(first.status().as_u16(), 429);
    assert_eq!(primary.received_requests().await.unwrap().len(), 2);
    accounts
        .switch(
            &Server::official(custom.uri(), "custom".into()),
            &preferences,
            true,
        )
        .unwrap();
    Mock::given(path("/auth/v1/user"))
        .respond_with(ResponseTemplate::new(502))
        .expect(1)
        .mount(&custom)
        .await;
    assert_eq!(
        accounts
            .client
            .user(&accounts.base, "custom", "fixture")
            .await
            .unwrap()
            .status(),
        502
    );
    assert!(alternate.received_requests().await.unwrap().is_empty());
    accounts.switch(&official, &preferences, false).unwrap();
    assert_eq!(accounts.client.fallback, Some(alternate.uri()));
}

#[test]
fn fallback_is_trusted_configuration_only() {
    let official = Server::official("https://example.invalid".into(), "public".into());
    for value in [
        "https://name@example.invalid",
        "https://example.invalid/?query",
        "http://127.0.0.1",
        "https://example.invalid/#fragment",
    ] {
        assert!(official.clone().with_fallback(value).is_err());
    }
    let server:Server = serde_json::from_value(json!({"backend_url":"https://custom.invalid","publishable_key":"fixture","fallback":"https://other.invalid"})).unwrap();
    let root = tempfile::tempdir().unwrap();
    assert!(server.open(root.path()).unwrap().client.fallback.is_none());
    assert!(
        official
            .with_fallback("https://EXAMPLE.invalid/")
            .unwrap()
            .open(root.path())
            .unwrap()
            .client
            .fallback
            .is_none()
    );
}

#[tokio::test]
async fn restores_and_rotates_only_the_refresh_token() {
    let server = MockServer::start().await;
    let root = tempfile::tempdir().unwrap();
    let mut first = Accounts::open(root.path(), &server.uri(), "test-key").unwrap();
    first.vault = Arc::new(MemoryVault::default());
    assert_eq!(first.refresh().await.unwrap(), None);
    login(&server, &first, false).await;
    let vault = first.vault.clone();
    drop(first);
    // Opening another server here would end this session as lost (RDEL-02):
    // `a_session_of_another_server_is_a_lost_session_at_startup`.
    let mut restored = Accounts::open(root.path(), &server.uri(), "test-key").unwrap();
    restored.vault = vault;
    Mock::given(method("POST"))
        .and(path("/auth/v1/token"))
        .and(query_param("grant_type", "refresh_token"))
        .and(body_json(json!({"refresh_token":"first"})))
        .respond_with(session("rotated", false))
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(restored.refresh().await.unwrap().unwrap().id, "account");
    assert_eq!(restored.vault.read().unwrap().as_deref(), Some("rotated"));
}

#[tokio::test]
async fn discards_only_explicitly_rejected_refresh_tokens() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    login(&server, &accounts, false).await;
    for (status, message, expected) in [
        (503, "invalid_grant", AuthError::Rejected(503)),
        (401, "bad API key", AuthError::Rejected(401)),
        (400, "Invalid Refresh Token", AuthError::Expired),
    ] {
        let _guard = Mock::given(path("/auth/v1/token"))
            .respond_with(ResponseTemplate::new(status).set_body_json(json!({"message":message})))
            .expect(1)
            .mount_as_scoped(&server)
            .await;
        assert_eq!(accounts.refresh().await, Err(expected));
        assert_eq!(accounts.vault.read().unwrap().is_none(), status == 400);
    }
}

#[tokio::test]
async fn anonymous_and_missing_sessions_do_not_register() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    let device = device();
    assert!(!accounts.register_if_authenticated(&device, true).await);
    login(&server, &accounts, true).await;
    assert!(!accounts.register_if_authenticated(&device, true).await);
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn serializes_registration_and_only_throttles_success() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    login(&server, &accounts, false).await;
    let device = device();
    let rpc = "/rest/v1/rpc/register_current_device";
    Mock::given(path(rpc))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    assert!(!accounts.register_if_authenticated(&device, false).await);
    let payload = serde_json::to_value(&device).unwrap();
    assert_eq!(payload["p_client_name"], "Nuvio Desktop");
    assert_eq!(payload["p_client_version"], "1.2.3");
    for key in ["p_installation_id", "p_platform", "p_device_name"] {
        assert!(!payload[key].as_str().unwrap().is_empty());
    }
    Mock::given(method("POST"))
        .and(path(rpc))
        .and(header("authorization", "Bearer test-access"))
        .and(header("apikey", "test-key"))
        .and(body_json(payload))
        .respond_with(ResponseTemplate::new(204))
        .expect(3)
        .mount(&server)
        .await;
    assert_eq!(
        tokio::join!(
            accounts.register_if_authenticated(&device, false),
            accounts.register_if_authenticated(&device, false)
        ),
        (true, true)
    );
    assert!(accounts.register_if_authenticated(&device, true).await);
    accounts.state.lock().await.registered = Some(Instant::now() - Duration::from_secs(900));
    assert!(accounts.register_if_authenticated(&device, false).await);
}

#[test]
fn refuses_cleartext_or_credential_bearing_endpoints() {
    for url in [
        "http://example.invalid",
        "https://user@example.invalid",
        "https://example.invalid/?key=fixture",
    ] {
        assert!(matches!(
            Accounts::new(url, "key", Database::open_in_memory().unwrap()),
            Err(AuthError::Configuration)
        ));
    }
}

#[tokio::test]
async fn guest_survives_restart_without_network_and_cannot_access_next_account() {
    let server = MockServer::start().await;
    let root = tempfile::tempdir().unwrap();
    let original = Database::open(&root.path().join("nuvio.db")).unwrap();
    original.set_setting("theme", "original").unwrap();
    let open = || Accounts::open(root.path(), &server.uri(), "test-key").unwrap();
    let first = open();
    let guest = first.sign_in_anonymously().await.unwrap();
    assert!(uuid::Uuid::parse_str(&guest.id).is_ok());
    first
        .with_account_data(&guest, |db| db.set_setting("theme", "guest"))
        .await
        .unwrap()
        .unwrap();
    drop(first);
    let mut restored = open();
    restored.vault = Arc::new(MemoryVault::default());
    assert_eq!(restored.refresh_if_due().await.unwrap(), Some(guest.clone()));
    assert_eq!(
        restored.sign_in("test", "fixture").await,
        Err(AuthError::ActiveSession)
    );
    assert_eq!(
        restored.database.get_setting("theme").unwrap().as_deref(),
        Some("guest")
    );
    restored.sign_out().await.unwrap();
    assert!(server.received_requests().await.unwrap().is_empty());
    login(&server, &restored, false).await;
    assert_eq!(
        restored.with_account_data(&guest, |_| ()).await,
        Err(AuthError::Expired)
    );
    assert_eq!(restored.database.get_setting("theme").unwrap(), None);
    assert_eq!(
        original.get_setting("theme").unwrap().as_deref(),
        Some("original")
    );
}

#[tokio::test]
async fn logout_cleans_local_state_even_when_remote_logout_fails() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    login(&server, &accounts, false).await;
    accounts.database.add_search_query(2, "private", 1).unwrap();
    Mock::given(method("POST"))
        .and(path("/auth/v1/logout"))
        .and(header("authorization", "Bearer test-access"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(accounts.sign_out().await, Err(AuthError::Rejected(503)));
    assert_eq!(accounts.current_user().await, None);
    assert!(!accounts.signed_out_notice().await);
    assert_eq!(accounts.vault.read().unwrap(), None);
    assert!(accounts.database.search_history(2).unwrap().is_empty());
}

#[tokio::test]
async fn expired_jwt_retries_once_with_the_rotated_token() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    Mock::given(method("GET"))
        .and(path("/auth/v1/user"))
        .and(header("authorization", "Bearer test-access"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({"message":"JWT expired"})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(query_param("grant_type", "refresh_token"))
        .and(body_json(json!({"refresh_token":"first"})))
        .respond_with(session("replacement", false))
        .expect(1)
        .mount(&server)
        .await;
    login(&server, &accounts, false).await;
    assert_eq!(accounts.vault.read().unwrap().as_deref(), Some("replacement"));
}

#[tokio::test]
async fn missing_credential_persists_notice_and_never_resurrects_a_stale_token() {
    let server = MockServer::start().await;
    let root = tempfile::tempdir().unwrap();
    let mut first = Accounts::open(root.path(), &server.uri(), "test-key").unwrap();
    first.vault = Arc::new(MemoryVault::default());
    login(&server, &first, false).await;
    first.vault.clear().unwrap();
    assert_eq!(first.refresh().await, Err(AuthError::Expired));
    drop(first);
    let mut restored = Accounts::open(root.path(), &server.uri(), "test-key").unwrap();
    restored.vault = Arc::new(MemoryVault::default());
    restored.vault.write("stale").unwrap();
    assert!(restored.signed_out_notice().await);
    assert_eq!(restored.refresh().await.unwrap(), None);
    restored.sign_in_anonymously().await.unwrap();
    assert!(!restored.signed_out_notice().await);
}

#[tokio::test]
async fn transient_validation_preserves_session_but_deleted_user_clears_it() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    Mock::given(path("/auth/v1/user"))
        .respond_with(ResponseTemplate::new(502).set_body_json(json!({"message":"User does not exist"})))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    login(&server, &accounts, false).await;
    Mock::given(query_param("grant_type", "refresh_token"))
        .respond_with(session("next", false))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/auth/v1/user"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message":"User does not exist"})))
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(accounts.refresh().await, Err(AuthError::Expired));
    assert!(accounts.signed_out_notice().await);
    assert!(accounts.current_user().await.is_none());
    assert_eq!(accounts.vault.read().unwrap(), None);
}

#[tokio::test]
async fn concurrent_expiry_checks_share_one_rotation_and_validation() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    Mock::given(path("/auth/v1/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id":"account"})))
        .expect(1)
        .mount(&server)
        .await;
    login(&server, &accounts, false).await;
    accounts.state.lock().await.expires = Some(Instant::now());
    Mock::given(query_param("grant_type", "refresh_token"))
        .respond_with(session("next", false))
        .expect(1)
        .mount(&server)
        .await;
    let (left, right) = tokio::join!(accounts.refresh_if_due(), accounts.refresh_if_due());
    assert_eq!(left.unwrap().unwrap(), right.unwrap().unwrap());
}

/// TST-31: Home's cached Continue Watching rows ask whether a registered account owns the
/// progress. A token refresh holds the session lock across the network (`refresh_locked`), and
/// `cloud_database` waits for it; `has_registered_session` answers at once and follows the saved
/// session through sign-in, sign-out and guest sessions.
#[tokio::test]
async fn registered_session_reads_without_the_session_lock() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    assert!(!accounts.has_registered_session());
    login(&server, &accounts, false).await;
    assert!(accounts.has_registered_session());

    let refreshing = accounts.state.lock().await;
    assert!(accounts.has_registered_session());
    assert!(
        tokio::time::timeout(Duration::from_millis(200), accounts.cloud_database())
            .await
            .is_err(),
        "the account database waits for the refresh"
    );
    drop(refreshing);
    assert!(accounts.cloud_database().await.is_some());

    let _ = accounts.sign_out().await;
    assert!(!accounts.has_registered_session());
    accounts.sign_in_anonymously().await.unwrap();
    assert!(!accounts.has_registered_session());
}

mod profiles {
    use super::*;
    use crate::profiles::{ProfileCreationResult, hash_pin};

    fn draft(index: Option<i32>, name: &str) -> ProfileDraft {
        ProfileDraft {
            profile_index: index,
            name: name.into(),
            avatar_color_hex: "#E53935".into(),
            avatar_id: Some("fox".into()),
            avatar_url: None,
            profile_background_id: None,
            profile_background_url: None,
            uses_primary_addons: false,
        }
    }

    fn remote_profile(index: i32, pin: bool, updated: &str) -> serde_json::Value {
        json!({
            "id": format!("row-{index}"), "user_id": "account", "profile_index": index,
            "name": format!("Profile {index}"), "avatar_color_hex": "#1E88E5",
            "pin_enabled": pin, "updated_at": updated
        })
    }

    #[test]
    fn pin_digest_matches_the_upstream_format() {
        assert_eq!(
            hash_pin(2, "abc", "1234"),
            "aed6477b00b4e1e94d7898284647ff276c17a5f4211511d0cac93106f0689d9b"
        );
    }

    #[tokio::test]
    async fn guest_profiles_are_local_capped_and_survive_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("account.db");
        let server = MockServer::start().await;
        let accounts = {
            let mut accounts =
                Accounts::new(&server.uri(), "test-key", Database::open(&path).unwrap()).unwrap();
            accounts.vault = Arc::new(MemoryVault::default());
            accounts
        };
        accounts.sign_in_anonymously().await.unwrap();
        let state = accounts.pull_profiles().await.unwrap();
        assert!(state.is_loaded && state.profiles.is_empty());
        for name in [
            "One", " Two ", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine",
        ] {
            accounts.save_profile(draft(None, name)).await.unwrap();
        }
        let state = accounts.profile_state().await.unwrap();
        let indices: Vec<i32> = state.profiles.iter().map(|p| p.profile_index).collect();
        assert_eq!(indices, [1, 2, 3, 4, 5, 6, 7, 8]);
        // APU-10: the name is kept as typed (`ProfileRepository.createProfile` does not trim it).
        assert_eq!(state.profiles[1].name, " Two ");
        let (state, active) = accounts.switch_profile(3).await.unwrap();
        assert_eq!(active, 3);
        assert!(state.has_ever_selected_profile);
        accounts.set_remember_last_profile(true).await.unwrap();
        drop(accounts);

        let accounts = {
            let mut accounts =
                Accounts::new(&server.uri(), "test-key", Database::open(&path).unwrap()).unwrap();
            accounts.vault = Arc::new(MemoryVault::default());
            accounts
        };
        let state = accounts.profile_state().await.unwrap();
        assert_eq!(state.active_profile.unwrap().profile_index, 3);
        assert!(state.remember_last_profile_enabled);
        // Guests have no backend to hold a PIN, so the lock is never offered as set.
        let result = accounts.set_pin(2, "1234", None).await.unwrap();
        assert!(!result.unlocked && result.message.is_some());
        assert!(accounts.verify_pin(2, "0000").await.unwrap().unlocked);
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn deleting_a_profile_removes_only_its_local_rows() {
        let server = MockServer::start().await;
        let accounts = accounts(&server);
        let user = accounts.sign_in_anonymously().await.unwrap();
        accounts.save_profile(draft(None, "Main")).await.unwrap();
        accounts.save_profile(draft(None, "Kids")).await.unwrap();
        accounts
            .with_account_data(&user, |db| {
                db.add_search_query(1, "main", 1).unwrap();
                db.add_search_query(2, "kids", 1).unwrap();
                db.set_setting(&nuvio_storage::profile_setting_key("theme.key", 2), "x")
                    .unwrap();
                db.set_setting("theme.key", "y").unwrap();
            })
            .await
            .unwrap();
        accounts.switch_profile(2).await.unwrap();
        assert!(accounts.delete_profile(1).await.is_err());
        let state = accounts.delete_profile(2).await.unwrap();
        assert_eq!(state.profiles.len(), 1);
        assert_eq!(state.active_profile.unwrap().profile_index, 1);
        accounts
            .with_account_data(&user, |db| {
                assert_eq!(db.search_history(1).unwrap().len(), 1);
                assert!(db.search_history(2).unwrap().is_empty());
                assert!(db.get_setting("theme.key_2").unwrap().is_none());
                assert_eq!(db.get_setting("theme.key").unwrap().as_deref(), Some("y"));
            })
            .await
            .unwrap();
        // A profile created again at index 2 starts empty.
        let state = accounts.save_profile(draft(None, "New")).await.unwrap();
        assert_eq!(state.profiles[1].profile_index, 2);
    }

    #[tokio::test]
    async fn account_profiles_push_the_whole_list_and_pull_back() {
        let server = MockServer::start().await;
        let accounts = accounts(&server);
        login(&server, &accounts, false).await;
        let mut second = remote_profile(2, false, "b");
        second["uses_primary_plugins"] = true.into();
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/sync_pull_profiles"))
            .and(header("authorization", "Bearer test-access"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!([second, remote_profile(1, false, "a")])),
            )
            .mount(&server)
            .await;
        let state = accounts.pull_profiles().await.unwrap();
        assert_eq!(state.profiles[0].profile_index, 1);
        assert_eq!(state.active_profile.unwrap().profile_index, 1);

        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/sync_push_profiles"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        let mut edit = draft(Some(2), "Renamed");
        edit.avatar_url = Some(" https://example.invalid/a.png ".into());
        accounts.save_profile(edit).await.unwrap();
        let pushes: Vec<serde_json::Value> = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path().ends_with("sync_push_profiles"))
            .map(|request| serde_json::from_slice(&request.body).unwrap())
            .collect();
        let body = &pushes[0];
        assert_eq!(body["p_client_max_profiles"], 8);
        assert!(
            body["p_origin_client_id"]
                .as_str()
                .unwrap()
                .starts_with("nuvio-mobile-")
        );
        let profiles = body["p_profiles"].as_array().unwrap();
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[1]["name"], "Renamed");
        // It still has the plugins of the primary profile, which the editor does not show.
        assert_eq!(profiles[1]["uses_primary_plugins"], true);
        assert_eq!(profiles[0]["uses_primary_plugins"], false);
        assert_eq!(profiles[1]["avatar_url"], "https://example.invalid/a.png");
        // A custom URL replaces the catalog avatar.
        assert!(profiles[1]["avatar_id"].is_null());
        assert_eq!(profiles[0]["name"], "Profile 1");
    }

    /// The list was read when the app started. Another device renamed one profile since, and deleted
    /// another.
    #[tokio::test]
    async fn editing_a_profile_leaves_what_another_device_did_to_the_others() {
        let server = MockServer::start().await;
        let accounts = accounts(&server);
        login(&server, &accounts, false).await;
        let pull = || Mock::given(method("POST")).and(path("/rest/v1/rpc/sync_pull_profiles"));
        let profiles = [1, 2, 3].map(|index| remote_profile(index, false, "a"));
        pull()
            .respond_with(ResponseTemplate::new(200).set_body_json(json!(profiles)))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        accounts.pull_profiles().await.unwrap();
        let mut renamed = remote_profile(2, false, "b");
        renamed["name"] = json!("Renamed elsewhere");
        let now = json!([remote_profile(1, false, "a"), renamed]);
        pull()
            .respond_with(ResponseTemplate::new(200).set_body_json(now))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/sync_push_profiles"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
        accounts.save_profile(draft(Some(1), "Mine")).await.unwrap();
        let requests = server.received_requests().await.unwrap();
        let push = requests
            .iter()
            .find(|request| request.url.path().ends_with("sync_push_profiles"))
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&push.body).unwrap();
        let sent = body["p_profiles"].as_array().unwrap().iter();
        let names: Vec<_> = sent.map(|profile| profile["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["Mine", "Renamed elsewhere"]);
    }

    #[tokio::test]
    async fn online_unlock_caches_the_pin_for_offline_use_until_the_profile_changes() {
        let server = MockServer::start().await;
        let accounts = accounts(&server);
        login(&server, &accounts, false).await;
        let pull = Mock::given(path("/rest/v1/rpc/sync_pull_profiles"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                remote_profile(1, false, "a"),
                remote_profile(2, true, "v1")
            ])))
            .mount_as_scoped(&server)
            .await;
        accounts.pull_profiles().await.unwrap();
        let verify = Mock::given(path("/rest/v1/rpc/verify_profile_pin"))
            .and(body_json(json!({"p_profile_id": 2, "p_pin": "1234"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"unlocked": true})))
            .mount_as_scoped(&server)
            .await;
        assert!(accounts.verify_pin(2, "1234").await.unwrap().unlocked);
        drop(verify);
        drop(pull);

        Mock::given(path("/rest/v1/rpc/verify_profile_pin"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        assert!(accounts.verify_pin(2, "1234").await.unwrap().unlocked);
        let wrong = accounts.verify_pin(2, "9999").await.unwrap();
        assert_eq!(wrong.message.as_deref(), Some("\u{2}pin_incorrect\u{3}"));

        Mock::given(path("/rest/v1/rpc/sync_pull_profiles"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                remote_profile(1, false, "a"),
                remote_profile(2, true, "v2")
            ])))
            .mount(&server)
            .await;
        accounts.pull_profiles().await.unwrap();
        let changed = accounts.verify_pin(2, "1234").await.unwrap();
        assert!(!changed.unlocked);
        assert!(changed.message.unwrap().contains("changed"));
        let offline = accounts.verify_pin(2, "1234").await.unwrap();
        assert!(offline.message.unwrap().contains("offline"));
    }

    #[tokio::test]
    async fn a_deleted_account_ends_the_session_from_a_profile_call() {
        let server = MockServer::start().await;
        let accounts = accounts(&server);
        login(&server, &accounts, false).await;
        Mock::given(path("/rest/v1/rpc/sync_pull_profiles"))
            .respond_with(ResponseTemplate::new(400).set_body_string("User not found"))
            .mount(&server)
            .await;
        assert_eq!(accounts.pull_profiles().await.unwrap_err(), AuthError::Expired);
        assert!(accounts.current_user().await.is_none());
        assert!(accounts.signed_out_notice().await);
    }

    #[test]
    fn primary_addons_follow_only_secondary_profiles() {
        let mut state = ProfileState::default();
        assert_eq!(state.addon_profile(3), 3);
        state.active_profile = Some(NuvioProfile {
            profile_index: 3,
            uses_primary_addons: true,
            ..NuvioProfile::default()
        });
        assert_eq!(state.addon_profile(3), 1);
        assert!(reserved_setting("profile_pin_3") && reserved_setting("profiles"));
        assert!(!reserved_setting("theme.key"));
    }

    #[tokio::test]
    async fn failed_profile_read_keeps_cached_list_loaded_and_create_fails() {
        let server = MockServer::start().await;
        let accounts = accounts(&server);
        login(&server, &accounts, false).await;
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/sync_pull_profiles"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let state = accounts.pull_profiles().await.unwrap();
        assert!(state.is_loaded);
        assert!(state.profiles.is_empty());
        let response = accounts
            .create_profile_result(draft(None, "New viewer"))
            .await
            .unwrap();
        assert_eq!(response.result, ProfileCreationResult::Failed);
        let pushes = server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|request| request.url.path().ends_with("sync_push_profiles"))
            .count();
        assert_eq!(pushes, 0);
    }

    #[tokio::test]
    async fn successful_refresh_after_failed_read_creates_separate_profile() {
        let server = MockServer::start().await;
        let accounts = accounts(&server);
        login(&server, &accounts, false).await;
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/sync_pull_profiles"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        assert!(accounts.pull_profiles().await.unwrap().profiles.is_empty());
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/sync_pull_profiles"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([remote_profile(1, false, "a")])))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/sync_push_profiles"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        let response = accounts
            .create_profile_result(draft(None, "New viewer"))
            .await
            .unwrap();
        assert_eq!(response.result, ProfileCreationResult::Created);
    }

    #[tokio::test]
    async fn guest_creation_reports_limit_and_requires_sign_in_without_session() {
        let server = MockServer::start().await;
        let accounts = accounts(&server);
        let missing = accounts
            .create_profile_result(draft(None, "No session"))
            .await
            .unwrap();
        assert_eq!(missing.result, ProfileCreationResult::SignInRequired);
        accounts.sign_in_anonymously().await.unwrap();
        accounts.pull_profiles().await.unwrap();
        for index in 0..8 {
            let response = accounts
                .create_profile_result(draft(None, &format!("Profile {index}")))
                .await
                .unwrap();
            assert_eq!(response.result, ProfileCreationResult::Created);
        }
        let response = accounts
            .create_profile_result(draft(None, "Overflow"))
            .await
            .unwrap();
        assert_eq!(response.result, ProfileCreationResult::LimitReached);
    }
}

mod cloud {
    use super::*;
    use nuvio_core::library::LibraryItem;
    use wiremock::matchers::body_partial_json;

    fn saved(id: &str) -> LibraryItem {
        LibraryItem {
            id: id.into(),
            kind: "movie".into(),
            name: id.into(),
            ..LibraryItem::default()
        }
    }

    #[tokio::test]
    async fn guests_have_no_cloud_database() {
        let server = MockServer::start().await;
        let accounts = accounts(&server);
        accounts.sign_in_anonymously().await.unwrap();
        assert!(accounts.cloud_database().await.is_none());
    }

    #[tokio::test]
    async fn library_bootstraps_from_snapshot_then_follows_the_delta_and_pushes_pending() {
        let server = MockServer::start().await;
        let accounts = accounts(&server);
        login(&server, &accounts, false).await;
        let db = accounts.cloud_database().await.unwrap();
        db.upsert_library_item(2, &saved("local")).unwrap();
        Mock::given(path("/rest/v1/rpc/sync_get_library_delta_cursor"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!(5)))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(path("/rest/v1/rpc/sync_pull_library"))
            .and(body_partial_json(json!({"p_profile_id": 2, "p_offset": 0})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"content_id": "remote", "content_type": "movie", "name": "Remote", "added_at": 3}
            ])))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(path("/rest/v1/rpc/sync_pull_library_delta"))
            .and(body_partial_json(json!({"p_since_event_id": 5})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"event_id": 6, "operation": "upsert", "content_id": "late", "content_type": "movie", "name": "Late"}
            ])))
            .mount(&server)
            .await;
        Mock::given(path("/rest/v1/rpc/sync_pull_library_delta"))
            .and(body_partial_json(json!({"p_since_event_id": 6})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        assert!(accounts.pull_library(&db, 2).await.unwrap());
        let mut ids: Vec<String> = db
            .load_library(2)
            .unwrap()
            .into_iter()
            .map(|item| item.id)
            .collect();
        ids.sort();
        assert_eq!(ids, ["late", "local", "remote"]);
        assert_eq!(db.library_sync_state(2).unwrap(), (6, true));

        Mock::given(path("/rest/v1/rpc/sync_push_library_items"))
            .and(body_partial_json(
                json!({"p_profile_id": 2, "p_items": [{"content_id": "local", "poster_shape": "POSTER"}]}),
            ))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        accounts.push_library(&db, 2).await.unwrap();
        assert!(db.library_pending(2).unwrap().is_empty());
        // Nothing pending: no request.
        accounts.push_library(&db, 2).await.unwrap();
    }

    /// Upstream PR #3021: the statuses travel both ways, and a library pulled before them is
    /// pulled in full once more, until the server sends them.
    #[tokio::test]
    async fn library_statuses_are_pulled_and_pushed() {
        let server = MockServer::start().await;
        let accounts = accounts(&server);
        login(&server, &accounts, false).await;
        let db = accounts.cloud_database().await.unwrap();
        Mock::given(path("/rest/v1/rpc/sync_get_library_delta_cursor"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!(5)))
            .expect(2)
            .mount(&server)
            .await;
        // The first answer has no statuses, the second one does.
        Mock::given(path("/rest/v1/rpc/sync_pull_library"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"content_id": "a", "content_type": "movie", "name": "A", "added_at": 3}
            ])))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(path("/rest/v1/rpc/sync_pull_library"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"content_id": "a", "content_type": "movie", "name": "A", "added_at": 3,
                 "status": "hold", "status_updated_at": 9}
            ])))
            .mount(&server)
            .await;
        Mock::given(path("/rest/v1/rpc/sync_pull_library_delta"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        accounts.pull_library(&db, 2).await.unwrap();
        assert!(db.library_needs_snapshot(2).unwrap());
        accounts.pull_library(&db, 2).await.unwrap();
        assert!(!db.library_needs_snapshot(2).unwrap());
        let item = db.load_library(2).unwrap().remove(0);
        assert_eq!(
            (item.status, item.status_updated_at),
            (Some(nuvio_core::library::TrackingListStatus::OnHold), 9)
        );
        // A third pull follows the delta only (the cursor is read twice in all).
        accounts.pull_library(&db, 2).await.unwrap();

        db.set_library_statuses(
            2,
            &[nuvio_core::library::LibraryStatusChange {
                content_id: "a".into(),
                content_type: "movie".into(),
                status: nuvio_core::library::TrackingListStatus::Completed,
                status_updated_at: 20,
            }],
        )
        .unwrap();
        Mock::given(path("/rest/v1/rpc/sync_push_library_items"))
            .and(body_partial_json(json!({"p_items": [
                {"content_id": "a", "status": "completed", "status_updated_at": 20}
            ]})))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        accounts.push_library(&db, 2).await.unwrap();
        assert!(db.library_pending(2).unwrap().is_empty());
    }

    #[tokio::test]
    async fn explicit_preferences_pull_uses_only_bound_identity_and_desktop_profile() {
        let server = MockServer::start().await;
        let accounts = accounts(&server);
        login(&server, &accounts, false).await;
        let user = accounts.current_user().await.unwrap();
        let other = User {
            id: "another".into(),
            ..user.clone()
        };
        let request_count = server.received_requests().await.unwrap().len();
        assert!(matches!(
            accounts.pull_profile_settings_for(&other, 2).await,
            Err(AuthError::Expired)
        ));
        assert_eq!(request_count, server.received_requests().await.unwrap().len());
        for (profile, payload) in [
            (2, json!([{"settings_json":{"features":{"player_settings":{}}}}])),
            (3, json!([{"settings_json":{"features":[]}}])),
            (4, json!([])),
        ] {
            Mock::given(method("POST"))
                .and(path("/rest/v1/rpc/sync_pull_profile_settings_blob"))
                .and(header("authorization", "Bearer test-access"))
                .and(body_json(json!({"p_profile_id":profile,"p_platform":"desktop"})))
                .respond_with(ResponseTemplate::new(200).set_body_json(payload))
                .expect(1)
                .mount(&server)
                .await;
        }
        assert!(
            accounts
                .pull_profile_settings_for(&user, 2)
                .await
                .unwrap()
                .is_some()
        );
        assert!(matches!(
            accounts.pull_profile_settings_for(&user, 3).await,
            Err(AuthError::InvalidResponse)
        ));
        assert!(
            accounts
                .pull_profile_settings_for(&user, 4)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn explicit_library_sync_revokes_old_handles_and_never_uses_another_account() {
        let server = MockServer::start().await;
        let accounts = accounts(&server);
        login(&server, &accounts, false).await;
        let user = accounts.current_user().await.unwrap();
        let db = accounts.cloud_database().await.unwrap();
        db.upsert_library_item(2, &saved("local")).unwrap();
        let prior_requests = server.received_requests().await.unwrap().len();
        let old_account = User {
            id: "other-account".into(),
            ..user.clone()
        };
        assert!(matches!(
            accounts.sync_library_for(&db, 2, &old_account).await,
            Err(AuthError::Expired)
        ));
        assert_eq!(server.received_requests().await.unwrap().len(), prior_requests);
        assert!(!db.library_pending(2).unwrap().is_empty());
        Mock::given(path("/rest/v1/rpc/sync_push_library_items"))
            .and(header("authorization", "Bearer test-access"))
            .and(body_partial_json(
                json!({"p_profile_id":2,"p_items":[{"content_id":"local"}]}),
            ))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(path("/rest/v1/rpc/sync_get_library_delta_cursor"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!(10)))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(path("/rest/v1/rpc/sync_pull_library"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{"content_id":"local","content_type":"movie","name":"Local"},{"content_id":"remote","content_type":"movie","name":"Remote"}])))
            .expect(1).mount(&server).await;
        Mock::given(path("/rest/v1/rpc/sync_pull_library_delta"))
            .and(body_partial_json(json!({"p_since_event_id":10})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .expect(1)
            .mount(&server)
            .await;
        assert!(accounts.sync_library_for(&db, 2, &user).await.unwrap());
        assert_eq!(db.load_library(2).unwrap().len(), 2);
        assert!(db.load_library(1).unwrap().is_empty());
        assert!(db.library_pending(2).unwrap().is_empty());
        accounts.invalidate_session().await.unwrap();
        assert!(matches!(
            accounts.sync_library_for(&db, 2, &user).await,
            Err(AuthError::Expired)
        ));
        assert!(db.load_library(2).is_err());
    }

    #[tokio::test]
    async fn explicit_progress_pull_uses_only_bound_identity_and_read_rpc() {
        let server = MockServer::start().await;
        let accounts = accounts(&server);
        login(&server, &accounts, false).await;
        let user = accounts.current_user().await.unwrap();
        let other = crate::User {
            id: "another-user".into(),
            ..user.clone()
        };
        let guest = crate::User {
            is_anonymous: true,
            ..user.clone()
        };
        let requests_after_login = server.received_requests().await.unwrap().len();
        for (u, profile) in [(&other, 2), (&guest, 2), (&user, 0)] {
            assert!(matches!(
                accounts.pull_watch_progress_for(u, profile).await,
                Err(AuthError::Expired)
            ));
        }
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            requests_after_login
        );
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/sync_pull_watch_progress"))
            .and(header("authorization", "Bearer test-access"))
            .and(body_json(json!({"p_profile_id":2})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"content_id":"tt1234567","content_type":"series","video_id":"tt1234567:2:4",
                 "season":2,"episode":4,"position":120000,"duration":2500000,"last_watched":1_730_000_000_000_i64}
            ])))
            .expect(1)
            .mount(&server)
            .await;
        let rows = accounts.pull_watch_progress_for(&user, 2).await.unwrap();
        assert_eq!(rows[0].resolved_progress_key(), "tt1234567_s2e4");
        assert_eq!(rows[0].position, 120_000);
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/sync_pull_watch_progress"))
            .and(body_json(json!({"p_profile_id":3})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!(["a".repeat(2 * 1024 * 1024)])))
            .expect(1)
            .mount(&server)
            .await;
        assert!(matches!(
            accounts.pull_watch_progress_for(&user, 3).await,
            Err(AuthError::InvalidResponse)
        ));
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            requests_after_login + 2
        );
    }

    #[tokio::test]
    async fn watch_progress_rpcs_map_rows_and_send_the_origin() {
        let server = MockServer::start().await;
        let accounts = accounts(&server);
        login(&server, &accounts, false).await;
        Mock::given(path("/rest/v1/rpc/sync_get_watch_progress_delta_cursor"))
            .and(body_partial_json(json!({"p_profile_id": 2})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!(41)))
            .mount(&server)
            .await;
        assert_eq!(accounts.watch_progress_delta_cursor(2).await.unwrap(), 41);
        Mock::given(path("/rest/v1/rpc/sync_pull_watch_progress"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"content_id": "show", "content_type": "series", "video_id": "show:1:2", "season": 1,
                 "episode": 2, "position": 90000, "duration": 3000000, "last_watched": 7, "progress_key": "show_s1e2"}
            ])))
            .mount(&server)
            .await;
        let rows = accounts.pull_watch_progress(2).await.unwrap();
        assert_eq!(
            (rows[0].season, rows[0].position, rows[0].progress_key.as_str()),
            (Some(1), 90_000, "show_s1e2")
        );
        Mock::given(path("/rest/v1/rpc/sync_pull_watch_progress_delta"))
            .and(body_partial_json(json!({"p_since_event_id": 41, "p_limit": 900})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"event_id": 42, "operation": "delete", "progress_key": "movie"}
            ])))
            .mount(&server)
            .await;
        let events = accounts.pull_watch_progress_delta(2, 41, 900).await.unwrap();
        assert_eq!(
            (
                events[0].event_id,
                events[0].operation.as_str(),
                events[0].video_id.as_str()
            ),
            (42, "delete", "")
        );
        Mock::given(path("/rest/v1/rpc/sync_push_watch_progress"))
            .and(body_partial_json(json!({"p_profile_id": 2, "p_entries": [
                {"content_id": "movie", "video_id": "movie", "season": null, "position": 5, "progress_key": "movie"}
            ]})))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        let record = nuvio_core::watch_progress::ProgressSyncRecord {
            content_id: "movie".into(),
            content_type: "movie".into(),
            video_id: "movie".into(),
            position: 5,
            progress_key: "movie".into(),
            ..Default::default()
        };
        accounts.push_watch_progress(2, &[record]).await.unwrap();
        Mock::given(path("/rest/v1/rpc/sync_delete_watch_progress"))
            .and(body_partial_json(json!({"p_profile_id": 2, "p_keys": ["movie"]})))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        accounts
            .delete_watch_progress(2, &["movie".into()])
            .await
            .unwrap();
        let pushed = server.received_requests().await.unwrap();
        let push = pushed
            .iter()
            .find(|request| request.url.path().ends_with("sync_push_watch_progress"))
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&push.body).unwrap();
        assert!(
            body["p_origin_client_id"]
                .as_str()
                .is_some_and(|id| !id.is_empty())
        );
        assert!(body["p_entries"][0].get("event_id").is_none());
    }

    #[tokio::test]
    async fn watched_rpcs_page_the_snapshot_and_send_the_origin() {
        let server = MockServer::start().await;
        let accounts = accounts(&server);
        login(&server, &accounts, false).await;
        Mock::given(path("/rest/v1/rpc/sync_get_watched_items_delta_cursor"))
            .and(body_partial_json(json!({"p_profile_id": 2})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!(17)))
            .mount(&server)
            .await;
        assert_eq!(accounts.watched_delta_cursor(2).await.unwrap(), 17);
        Mock::given(path("/rest/v1/rpc/sync_pull_watched_items"))
            .and(body_partial_json(json!({"p_page": 1, "p_page_size": 2})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"content_id": "movie", "content_type": "movie"},
                {"content_id": "show", "content_type": "series", "title": "Pilot", "season": 1, "episode": 1,
                 "watched_at": 20240102030405_i64}
            ])))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(path("/rest/v1/rpc/sync_pull_watched_items"))
            .and(body_partial_json(json!({"p_page": 2, "p_page_size": 2})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"content_id": "other", "content_type": "movie", "watched_at": 9}
            ])))
            .expect(1)
            .mount(&server)
            .await;
        let rows = accounts.pull_watched(2, 2).await.unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!((rows[0].title.as_str(), rows[0].watched_at), ("", 0));
        assert_eq!(
            (rows[1].season, rows[1].watched_at),
            (Some(1), 20_240_102_030_405)
        );
        Mock::given(path("/rest/v1/rpc/sync_pull_watched_items_delta"))
            .and(body_partial_json(json!({"p_since_event_id": 17, "p_limit": 900})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"event_id": 18, "operation": "delete", "content_id": "movie", "content_type": "movie"}
            ])))
            .mount(&server)
            .await;
        let events = accounts.pull_watched_delta(2, 17, 900).await.unwrap();
        assert_eq!((events[0].event_id, events[0].operation.as_str()), (18, "delete"));
        Mock::given(path("/rest/v1/rpc/sync_push_watched_items"))
            .and(body_partial_json(json!({"p_profile_id": 2, "p_items": [
                {"content_id": "show", "content_type": "series", "title": "Pilot", "season": 1, "episode": 2,
                 "watched_at": 5}
            ]})))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        let record = nuvio_core::watched::WatchedSyncRecord {
            content_id: "show".into(),
            content_type: "series".into(),
            title: "Pilot".into(),
            season: Some(1),
            episode: Some(2),
            watched_at: 5,
        };
        accounts.push_watched(2, &[record]).await.unwrap();
        Mock::given(path("/rest/v1/rpc/sync_delete_watched_items"))
            .and(body_partial_json(json!({"p_profile_id": 2, "p_keys": [
                {"content_id": "movie", "season": null, "episode": null}
            ]})))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        let key = nuvio_core::watched::WatchedDeleteKey {
            content_id: "movie".into(),
            ..Default::default()
        };
        accounts.delete_watched(2, &[key]).await.unwrap();
        let requests = server.received_requests().await.unwrap();
        for name in ["sync_push_watched_items", "sync_delete_watched_items"] {
            let request = requests
                .iter()
                .find(|request| request.url.path().ends_with(name))
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            assert!(
                body["p_origin_client_id"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty())
            );
        }
    }

    #[tokio::test]
    async fn addons_and_home_blob_use_the_profile_and_platform() {
        let server = MockServer::start().await;
        let accounts = accounts(&server);
        login(&server, &accounts, false).await;
        Mock::given(method("GET"))
            .and(path("/rest/v1/addons"))
            .and(query_param("profile_id", "eq.3"))
            .and(query_param("order", "sort_order.asc"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"url": "https://a.example.invalid/manifest.json", "name": null, "enabled": false, "sort_order": 0}
            ])))
            .mount(&server)
            .await;
        let rows = accounts.pull_addon_rows(3).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].enabled);
        Mock::given(path("/rest/v1/rpc/sync_push_addons"))
            .and(body_partial_json(json!({"p_profile_id": 3, "p_addons": [{"url": "u", "name": "", "enabled": true, "sort_order": 0}]})))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        accounts
            .push_addons(
                3,
                &[AddonPushItem {
                    url: "u".into(),
                    name: String::new(),
                    enabled: true,
                    sort_order: 0,
                }],
            )
            .await
            .unwrap();
        Mock::given(path("/rest/v1/rpc/sync_pull_home_catalog_settings"))
            .and(body_partial_json(
                json!({"p_profile_id": 3, "p_platform": "home_catalog_shared"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"profile_id": 3, "settings_json": {"items": [], "extra": true}}
            ])))
            .mount(&server)
            .await;
        let blob = accounts.pull_home_catalog(3).await.unwrap().unwrap();
        assert_eq!(blob["extra"], true);

        Mock::given(method("GET"))
            .and(path("/rest/v1/plugins"))
            .and(query_param("profile_id", "eq.3"))
            .and(query_param("select", "url,name,enabled,sort_order"))
            .and(query_param("order", "sort_order.asc"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"url": "https://plugins.example.invalid/manifest.json", "name": "Synthetic", "enabled": true, "sort_order": 0}
            ])))
            .expect(1)
            .mount(&server)
            .await;
        let rows = accounts.pull_plugin_rows(3).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].url, "https://plugins.example.invalid/manifest.json");
        Mock::given(path("/rest/v1/rpc/sync_push_plugins"))
            .and(body_json(json!({
                "p_profile_id": 3,
                "p_plugins": [
                    {"url": "https://plugins.example.invalid/a/manifest.json", "name": "A", "enabled": true, "sort_order": 0},
                    {"url": "https://plugins.example.invalid/b/manifest.json", "name": "B", "enabled": true, "sort_order": 1}
                ]
            })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        accounts
            .push_plugins(
                3,
                &[
                    PluginPushItem {
                        url: "https://plugins.example.invalid/a/manifest.json".into(),
                        name: "A".into(),
                        enabled: true,
                        sort_order: 0,
                    },
                    PluginPushItem {
                        url: "https://plugins.example.invalid/b/manifest.json".into(),
                        name: "B".into(),
                        enabled: true,
                        sort_order: 1,
                    },
                ],
            )
            .await
            .unwrap();
    }
}

fn library_item_for_push(id: &str) -> nuvio_core::library::LibraryItem {
    nuvio_core::library::LibraryItem {
        id: id.into(),
        kind: "movie".into(),
        name: id.into(),
        ..Default::default()
    }
}

fn pushed_ids(requests: &[wiremock::Request], rpc: &str, field: &str) -> Vec<String> {
    requests
        .iter()
        .filter(|request| request.url.path() == format!("/rest/v1/rpc/{rpc}"))
        .flat_map(|request| {
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            body[field]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|row| row["content_id"].as_str().map(str::to_owned))
        })
        .collect()
}

/// CS-04: upstream `LibraryRepository.kt:630-634` drops `srv1:` items from both library push
/// batches; pending marks are still cleared.
#[tokio::test]
async fn library_push_never_sends_media_server_items() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    login(&server, &accounts, false).await;
    let db = accounts.cloud_database().await.unwrap();
    db.upsert_library_item(1, &library_item_for_push("srv1:connection:item"))
        .unwrap();
    db.upsert_library_item(1, &library_item_for_push("srv1:connection:gone"))
        .unwrap();
    db.upsert_library_item(1, &library_item_for_push("tt0000001"))
        .unwrap();
    db.remove_library_item(1, "movie", "srv1:connection:gone")
        .unwrap();
    for rpc in ["sync_push_library_items", "sync_delete_library_items"] {
        Mock::given(path(format!("/rest/v1/rpc/{rpc}")))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
    }
    accounts.push_library(&db, 1).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    let upserts = pushed_ids(&requests, "sync_push_library_items", "p_items");
    let deletes = pushed_ids(&requests, "sync_delete_library_items", "p_keys");
    assert_eq!(upserts, vec!["tt0000001".to_owned()]);
    assert!(deletes.is_empty());
    assert!(db.library_pending(1).unwrap().is_empty());
}

/// Destructive-ops audit DEL-09: an invalidated session is only cleared locally (no logout with
/// the rejected token), wipes the account tables and reports the signed-out notice, like
/// `clearLocalSessionAfterRemoteInvalidation` → `resetAfterLostSession`.
#[tokio::test]
async fn invalidated_session_clears_locally_and_reports_the_notice() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    login(&server, &accounts, false).await;
    Mock::given(method("POST"))
        .and(path("/auth/v1/logout"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&server)
        .await;
    accounts.database.set_setting("theme.key", "ocean").unwrap();
    accounts.invalidate_session().await.unwrap();
    assert!(accounts.current_user().await.is_none());
    assert!(accounts.signed_out_notice().await);
    assert_eq!(accounts.vault.read().unwrap(), None);
    assert_eq!(accounts.database.get_setting("theme.key").unwrap(), None);
}

/// Destructive-ops DEL-05/DEL-06: an ended session asks the app once for the device-file wipe and
/// deletes the stored sync client id (`nuvio_sync_client_identity`), while this process keeps
/// using its id; a sign-out with no active session asks nothing.
#[tokio::test]
async fn an_ended_session_requests_the_device_wipe_once_and_drops_the_stored_client_id() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    accounts.sign_in_anonymously().await.unwrap();
    let id = installation_id(&accounts.database).unwrap();
    assert!(!accounts.take_ended_session());
    accounts.sign_out().await.unwrap();
    assert!(accounts.take_ended_session());
    assert!(!accounts.take_ended_session());
    assert_eq!(accounts.database.get_setting("client_instance_id").unwrap(), None);
    assert_eq!(installation_id(&accounts.database).unwrap(), id);
    accounts.sign_out().await.unwrap();
    assert!(!accounts.take_ended_session());
}

/// Review RDEL-02: after the wipe forgot the custom server, this process still ran on it, so the
/// next sign-in was saved under the custom endpoint. The next launch, on the official server,
/// opens normally: the stored session is lost like upstream's `resetAfterLostSession` (account
/// rows wiped, `Lost` with its notice, device wipe requested, sync client id dropped) and the
/// custom server's refresh token is dropped by the first `refresh_if_due`.
#[tokio::test]
async fn a_session_of_another_server_is_a_lost_session_at_startup() {
    let custom = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("account.db");
    let mut accounts = Accounts::new(&custom.uri(), "test-key", Database::open(&path).unwrap()).unwrap();
    accounts.vault = Arc::new(MemoryVault::default());
    login(&custom, &accounts, false).await;
    installation_id(&accounts.database).unwrap();
    accounts.database.set_setting("theme.key", "private").unwrap();
    drop(accounts);

    let mut next = Accounts::new(
        "https://official.invalid",
        "test-key",
        Database::open(&path).unwrap(),
    )
    .expect("the next launch on the official server opens");
    next.vault = Arc::new(MemoryVault::default());
    let stale = Arc::new(MemoryVault::default());
    stale.write("custom-refresh").unwrap();
    *next.stale_credential.lock().unwrap() = Some(stale.clone() as Arc<dyn Vault>);
    assert!(next.signed_out_notice().await);
    assert_eq!(next.current_user().await, None);
    assert_eq!(next.database.get_setting("theme.key").unwrap(), None);
    assert_eq!(next.database.get_setting("client_instance_id").unwrap(), None);
    assert!(next.take_ended_session());
    assert!(!next.take_ended_session());
    assert_eq!(next.refresh_if_due().await.unwrap(), None);
    assert_eq!(stale.read().unwrap(), None);
    // The lost session is stored: the launch after that is an ordinary signed-out start.
    drop(next);
    let again = Accounts::new(
        "https://official.invalid",
        "test-key",
        Database::open(&path).unwrap(),
    )
    .unwrap();
    assert!(again.signed_out_notice().await);
    assert!(again.stale_credential.lock().unwrap().is_none());
    assert!(!again.take_ended_session());
}

/// Review RDEL-02: an unreadable stored session no longer stops the launch; it is a lost session.
#[tokio::test]
async fn an_unreadable_stored_session_is_a_lost_session_at_startup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("account.db");
    let database = Database::open(&path).unwrap();
    database.replace_session("{\"FutureVariant\":{}}", false).unwrap();
    database.set_setting("theme.key", "private").unwrap();
    drop(database);
    let accounts = Accounts::new(
        "https://official.invalid",
        "test-key",
        Database::open(&path).unwrap(),
    )
    .expect("the launch opens");
    assert!(accounts.signed_out_notice().await);
    assert_eq!(accounts.database.get_setting("theme.key").unwrap(), None);
    assert!(accounts.take_ended_session());
}

/// Review RDEL-01: a PostgREST 401 "JWT expired" is refreshed inside `authorized` (upstream
/// `refreshRejected()`); after a successful refresh the session stays valid and the error is not
/// `Expired` with a lost session, so `auth::sign_out_if_session_invalid` keeps it, as
/// `AuthRepository.signOutIfSessionInvalid` does.
#[tokio::test]
async fn a_401_after_a_successful_refresh_keeps_the_session() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    login(&server, &accounts, false).await;
    Mock::given(method("POST"))
        .and(path("/rest/v1/rpc/sync_pull_calendar_series"))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({"code":"PGRST303","message":"JWT expired"})),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/auth/v1/token"))
        .and(query_param("grant_type", "refresh_token"))
        .respond_with(session("second", false))
        .expect(1)
        .mount(&server)
        .await;
    let error = accounts.pull_calendar_series(1, None).await.unwrap_err();
    assert_eq!(error, AuthError::Rejected(401));
    assert!(accounts.current_user().await.is_some());
    assert!(!accounts.signed_out_notice().await);
    assert!(!accounts.take_ended_session());
    assert_eq!(accounts.vault.read().unwrap().as_deref(), Some("second"));
}

/// Review RDEL-01: the two cases upstream signs out for both end as `Expired` with the session
/// `Lost` (a rejected refresh after "JWT expired", a deleted account), while an `Expired` from a
/// call made after a sign-out leaves the session `SignedOut` (no lost-session wipe, no notice).
#[tokio::test]
async fn only_a_session_lost_inside_accounts_reads_as_lost() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    login(&server, &accounts, false).await;
    Mock::given(method("POST"))
        .and(path("/rest/v1/rpc/sync_pull_calendar_series"))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({"code":"PGRST303","message":"JWT expired"})),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/auth/v1/token"))
        .and(query_param("grant_type", "refresh_token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(
            json!({"error":"invalid_grant","error_description":"Invalid Refresh Token: Refresh Token Not Found"}),
        ))
        .mount(&server)
        .await;
    assert_eq!(
        accounts.pull_calendar_series(1, None).await.unwrap_err(),
        AuthError::Expired
    );
    assert!(accounts.signed_out_notice().await);
    assert!(accounts.take_ended_session());

    let deleted = MockServer::start().await;
    let accounts = self::accounts(&deleted);
    login(&deleted, &accounts, false).await;
    Mock::given(method("POST"))
        .and(path("/rest/v1/rpc/sync_pull_calendar_series"))
        .respond_with(ResponseTemplate::new(409).set_body_json(json!({
            "message":"insert or update violates foreign key constraint on auth.users"
        })))
        .mount(&deleted)
        .await;
    assert_eq!(
        accounts.pull_calendar_series(1, None).await.unwrap_err(),
        AuthError::Expired
    );
    assert!(accounts.signed_out_notice().await);
    assert!(accounts.take_ended_session());

    let signed_out = MockServer::start().await;
    let accounts = self::accounts(&signed_out);
    login(&signed_out, &accounts, false).await;
    accounts.sign_out().await.unwrap_or(());
    assert!(accounts.take_ended_session());
    assert_eq!(
        accounts.pull_calendar_series(1, None).await.unwrap_err(),
        AuthError::Expired
    );
    assert!(!accounts.signed_out_notice().await);
    assert!(!accounts.take_ended_session());
}

/// Review control: the device wipe is requested only when an active session ends. A failed
/// password sign-in (even with `invalid_grant`), a refresh that fails with a server error and a
/// guest profile switch request nothing; a refresh rejected as invalid (lost session) and a guest
/// sign-out (upstream `signOut` also wipes for a guest) request it exactly once.
#[tokio::test]
async fn the_device_wipe_is_requested_only_when_an_active_session_ends() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    Mock::given(method("POST"))
        .and(path("/auth/v1/token"))
        .and(query_param("grant_type", "password"))
        .and(body_json(
            json!({"email":"wrong@example.invalid", "password":"fixture"}),
        ))
        .respond_with(
            ResponseTemplate::new(400).set_body_json(
                json!({"error":"invalid_grant","error_description":"Invalid login credentials"}),
            ),
        )
        .mount(&server)
        .await;
    assert!(
        accounts
            .sign_in("wrong@example.invalid", "fixture")
            .await
            .is_err()
    );
    assert!(!accounts.take_ended_session());
    assert!(!accounts.signed_out_notice().await);

    login(&server, &accounts, false).await;
    Mock::given(method("POST"))
        .and(path("/auth/v1/token"))
        .and(query_param("grant_type", "refresh_token"))
        .respond_with(ResponseTemplate::new(503).set_body_string("upstream unavailable"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    assert!(accounts.refresh().await.is_err());
    assert!(accounts.current_user().await.is_some());
    assert!(!accounts.take_ended_session());

    Mock::given(method("POST"))
        .and(path("/auth/v1/token"))
        .and(query_param("grant_type", "refresh_token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(
            json!({"error":"invalid_grant","error_description":"Invalid Refresh Token: Refresh Token Not Found"}),
        ))
        .mount(&server)
        .await;
    assert_eq!(accounts.refresh().await.unwrap_err(), AuthError::Expired);
    assert!(accounts.signed_out_notice().await);
    assert!(accounts.take_ended_session());
    assert!(!accounts.take_ended_session());

    let guest = MockServer::start().await;
    let guest = self::accounts(&guest);
    guest.sign_in_anonymously().await.unwrap();
    for name in ["Main", "Kids"] {
        guest
            .save_profile(ProfileDraft {
                profile_index: None,
                name: name.into(),
                avatar_color_hex: "#1E88E5".into(),
                avatar_id: None,
                avatar_url: None,
                profile_background_id: None,
                profile_background_url: None,
                uses_primary_addons: false,
            })
            .await
            .unwrap();
    }
    guest.switch_profile(2).await.unwrap();
    assert!(!guest.take_ended_session());
    guest.sign_out().await.unwrap();
    assert!(guest.take_ended_session());
}

/// Review RDEL-03: an ended session asks for the device wipe also after a restart that came before
/// the app took it (a session lost in a background call, then the app closed); once taken, never
/// again. The UI can neither read nor write the stored request.
#[tokio::test]
async fn the_device_wipe_request_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("account.db");
    let server = MockServer::start().await;
    let mut accounts = Accounts::new(&server.uri(), "test-key", Database::open(&file).unwrap()).unwrap();
    accounts.vault = Arc::new(MemoryVault::default());
    login(&server, &accounts, false).await;
    Mock::given(method("POST"))
        .and(path("/auth/v1/token"))
        .and(query_param("grant_type", "refresh_token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(
            json!({"error":"invalid_grant","error_description":"Invalid Refresh Token: Refresh Token Not Found"}),
        ))
        .mount(&server)
        .await;
    assert_eq!(accounts.refresh().await.unwrap_err(), AuthError::Expired);
    drop(accounts);
    let restarted = Accounts::new(&server.uri(), "test-key", Database::open(&file).unwrap()).unwrap();
    assert!(restarted.signed_out_notice().await);
    assert!(restarted.take_ended_session());
    assert!(!restarted.take_ended_session());
    drop(restarted);
    let again = Accounts::new(&server.uri(), "test-key", Database::open(&file).unwrap()).unwrap();
    assert!(!again.take_ended_session());
    assert!(reserved_setting("account.device_wipe_pending"));
}

/// Investigation (Watch Party button, 2026-12-18): an official-server session is never a
/// "session of another server" for any URL form the app can produce for the same server
/// (trailing slash, host case, primary with or without the fallback endpoint).
#[tokio::test]
async fn an_official_session_survives_every_url_form_of_the_same_server() {
    let forms = [
        "https://official.invalid",
        "https://official.invalid/",
        "https://OFFICIAL.invalid",
        "https://Official.Invalid//",
    ];
    for stored in forms {
        for opened in forms {
            for fallback in ["", "https://fallback.invalid", "https://fallback.invalid/"] {
                let dir = tempfile::tempdir().unwrap();
                let base = {
                    let first = Server::official(stored.into(), "test-key".into())
                        .with_fallback(fallback)
                        .unwrap()
                        .open(dir.path())
                        .unwrap();
                    // What `accept_session` stores for a signed-in account.
                    let saved = format!(
                        r#"{{"Remote":{{"endpoint":"{}","id":"account","email":null}}}}"#,
                        first.base
                    );
                    first.database.replace_session(&saved, false).unwrap();
                    first.database.set_setting("theme.key", "kept").unwrap();
                    first
                        .database
                        .set_setting(crate::device::ID_KEY, "device")
                        .unwrap();
                    first.base.clone()
                };
                let next = Server::official(opened.into(), "test-key".into())
                    .with_fallback(fallback)
                    .unwrap()
                    .open(dir.path())
                    .expect("the launch opens");
                let case = format!("stored {stored} ({base}), opened {opened}, fallback {fallback:?}");
                assert_eq!(next.base, base, "{case}");
                assert!(next.stale_credential.lock().unwrap().is_none(), "{case}");
                assert!(!next.signed_out_notice().await, "{case}");
                assert!(!next.take_ended_session(), "{case}");
                assert_eq!(
                    next.database.get_setting("theme.key").unwrap().as_deref(),
                    Some("kept"),
                    "{case}"
                );
                assert_eq!(
                    next.database
                        .get_setting(crate::device::ID_KEY)
                        .unwrap()
                        .as_deref(),
                    Some("device"),
                    "{case}"
                );
            }
        }
    }
}

#[tokio::test]
async fn work_of_one_account_never_sends_as_another() {
    let server = MockServer::start().await;
    let accounts = accounts(&server);
    login(&server, &accounts, false).await;
    Mock::given(path("/rest/v1/rpc/sync_pull_watch_progress"))
        .and(header("authorization", "Bearer test-access"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&server)
        .await;
    let owner = accounts.current_user().await.unwrap();
    let previous = User {
        id: "previous".into(),
        ..owner.clone()
    };
    let refused = accounts.as_user(&previous, accounts.pull_watch_progress(2)).await;
    assert_eq!(refused, Err(AuthError::Expired));
    let refused = accounts
        .as_user(&previous, accounts.delete_watch_progress(2, &["row".into()]))
        .await;
    assert_eq!(refused, Err(AuthError::Expired));
    let allowed = accounts.as_user(&owner, accounts.pull_watch_progress(2)).await;
    assert_eq!(allowed, Ok(Vec::new()));
}
