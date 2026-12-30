use super::{Accounts, AuthError, Backend, Device, Duration, Serialize, Session, Url};
use serde_json::{Value, json};

pub struct DeviceLink {
    client: Backend,
    base: String,
    key: String,
    redirect: String,
    name: String,
}

pub struct LinkGrant(String, Session);

#[derive(Serialize, Clone)]
#[serde(tag = "phase", rename_all = "camelCase")]
pub enum LinkStatus {
    Waiting { code: String, url: String },
    Completing,
}

impl Accounts {
    /// Configure only the link capability from the explicitly chosen, validated server.
    /// No account identity, tokens, or credential storage behavior is changed.
    pub fn configure_device_link(&mut self, advertised: bool, custom: bool) {
        self.device_link_mode = advertised.then_some(custom);
    }

    pub fn supports_configured_device_link(&self) -> bool {
        self.device_link_mode.is_some()
    }

    pub fn configured_device_link(&self) -> Result<DeviceLink, AuthError> {
        self.device_link(self.device_link_mode.ok_or(AuthError::Configuration)?)
    }

    pub fn device_link(&self, custom: bool) -> Result<DeviceLink, AuthError> {
        Ok(DeviceLink {
            client: self.client.clone(),
            base: self.base.clone(),
            key: self.api_key.clone(),
            redirect: if custom {
                format!("{}/link", self.base)
            } else {
                "https://nuvio.tv/link".into()
            },
            name: Device::current(&self.database, env!("CARGO_PKG_VERSION"))
                .map_err(|_| AuthError::Storage)?
                .p_device_name,
        })
    }

    pub async fn accept_link(&self, grant: LinkGrant) -> Result<(), AuthError> {
        let mut state = self.state.lock().await;
        if self.base != grant.0 || state.saved.active() {
            return Err(AuthError::ActiveSession);
        }
        self.accept_session(&mut state, grant.1).await.map(|_| ())
    }
}

impl DeviceLink {
    async fn post(&self, path: &str, body: Value) -> Result<Value, AuthError> {
        let request = self
            .client
            .post(format!("{}{path}", self.base))
            .header("apikey", &self.key)
            .bearer_auth(&self.key)
            .json(&body);
        self.client
            .send(request)
            .await?
            .error_for_status()
            .map_err(|_| AuthError::Transport)?
            .json()
            .await
            .map_err(|_| AuthError::InvalidResponse)
    }

    pub async fn run(
        &self,
        notify: impl Fn(LinkStatus) -> Result<(), AuthError>,
    ) -> Result<LinkGrant, AuthError> {
        let nonce = uuid::Uuid::new_v4().to_string();
        let response = self
            .post(
                "/rest/v1/rpc/start_device_login_session",
                json!({
                    "p_device_nonce": nonce, "p_redirect_base_url": self.redirect,
                    "p_device_name": self.name, "p_device_type": "mobile"
                }),
            )
            .await?;
        let start = &response[0];
        let field = |key: &str| {
            start[key]
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .ok_or(AuthError::InvalidResponse)
        };
        let internal = field("device_code")?;
        let mut code: String = field("user_code")?
            .to_uppercase()
            .chars()
            .filter(|ch| ch.is_alphanumeric())
            .take(6)
            .collect();
        if code.is_empty() {
            return Err(AuthError::InvalidResponse);
        }
        if let Some((index, _)) = code.char_indices().nth(3) {
            code.insert(index, '-');
        }
        let url = Url::parse(field("verification_uri_complete")?).map_err(|_| AuthError::InvalidResponse)?;
        let expected = Url::parse(&self.redirect).map_err(|_| AuthError::Configuration)?;
        if url.origin() != expected.origin() || !url.username().is_empty() || url.password().is_some() {
            return Err(AuthError::InvalidResponse);
        }
        notify(LinkStatus::Waiting {
            code,
            url: url.into(),
        })?;
        let interval = start["poll_interval_seconds"].as_i64().unwrap_or(3).clamp(2, 10);
        let mut failures = 0;
        for _ in 0..120 {
            tokio::time::sleep(Duration::from_secs(interval as u64)).await;
            let result = self
                .post(
                    "/rest/v1/rpc/poll_tv_login_session",
                    json!({"p_code": internal, "p_device_nonce": nonce}),
                )
                .await;
            let Some(status) = result.as_ref().ok().and_then(|value| value[0]["status"].as_str()) else {
                failures += 1;
                if failures >= 3 {
                    return Err(AuthError::Transport);
                }
                continue;
            };
            failures = 0;
            match status.trim().to_ascii_lowercase().as_str() {
                "pending" => continue,
                "approved" => {
                    notify(LinkStatus::Completing)?;
                    let mut payload = self
                        .post(
                            "/functions/v1/tv-logins-exchange",
                            json!({"code": internal, "device_nonce": nonce}),
                        )
                        .await?;
                    if payload["user"].is_null() {
                        let token = payload["access_token"]
                            .as_str()
                            .filter(|token| !token.trim().is_empty())
                            .ok_or(AuthError::InvalidResponse)?;
                        let user: Value = self
                            .client
                            .user(&self.base, &self.key, token)
                            .await?
                            .error_for_status()
                            .map_err(|_| AuthError::Transport)?
                            .json()
                            .await
                            .map_err(|_| AuthError::InvalidResponse)?;
                        payload["user"] = user;
                    }
                    let session: Session =
                        serde_json::from_value(payload).map_err(|_| AuthError::InvalidResponse)?;
                    if session.expires_in.unwrap_or_default() == 0 {
                        return Err(AuthError::InvalidResponse);
                    }
                    session.check()?;
                    return Ok(LinkGrant(self.base.clone(), session));
                }
                _ => return Err(AuthError::Expired),
            }
        }
        Err(AuthError::Expired)
    }
}
