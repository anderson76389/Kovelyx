//! `PartyApi` RPC contract (`PartyApi.kt`) and the Supabase PostgREST transport.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::models::{
    PartyChatHistory, PartyChatSendResult, PartyMedia, PartyPlayback, PartyPreview, PartySnapshot,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartyIdentity {
    pub device_id: String,
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub avatar_color: Option<String>,
    pub profile_index: Option<i32>,
}

/// Transport errors stay free of URLs, tokens and response bodies (privacy rule).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartyTransportError {
    Configuration,
    Network,
    Rejected { status: u16, code: Option<String> },
    InvalidResponse,
}

/// `PartyApi` calls: a tiny RPC seam so the session can run against the real PostgREST client
/// or a local mock server.
pub trait PartyRpc: Send + Sync {
    fn rpc<'a>(
        &'a self,
        function: &'a str,
        params: Value,
    ) -> Pin<Box<dyn Future<Output = Result<Value, PartyTransportError>> + Send + 'a>>;
}

type TokenProvider = Arc<dyn Fn() -> Option<String> + Send + Sync>;

/// Supabase PostgREST RPC transport (`POST {base}/rest/v1/rpc/{fn}` with `apikey` + bearer JWT).
pub struct SupabasePartyRpc {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
    token_provider: TokenProvider,
}

impl SupabasePartyRpc {
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        token_provider: TokenProvider,
    ) -> Result<Self, PartyTransportError> {
        let base_url = base_url.into().trim().trim_end_matches('/').to_owned();
        let parsed = reqwest::Url::parse(&base_url).map_err(|_| PartyTransportError::Configuration)?;
        if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
            return Err(PartyTransportError::Configuration);
        }
        let api_key = api_key.into();
        if api_key.trim().is_empty() {
            return Err(PartyTransportError::Configuration);
        }
        // SupabaseClientBuilder default requestTimeout is 10 s; SupabaseProvider does not override it.
        let client = reqwest::Client::builder()
            // `SupabaseProvider` sends the app's User-Agent with every request (PR #1517).
            .user_agent(nuvio_core::app_user_agent::app_user_agent())
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| PartyTransportError::Configuration)?;
        Ok(Self {
            client,
            base_url,
            api_key,
            token_provider,
        })
    }
}

impl PartyRpc for SupabasePartyRpc {
    fn rpc<'a>(
        &'a self,
        function: &'a str,
        params: Value,
    ) -> Pin<Box<dyn Future<Output = Result<Value, PartyTransportError>> + Send + 'a>> {
        Box::pin(async move {
            if function.is_empty()
                || !function
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '_')
            {
                return Err(PartyTransportError::InvalidResponse);
            }
            // The URL is never logged or included in errors.
            let url = format!("{}/rest/v1/rpc/{}", self.base_url, function);
            let mut request = self
                .client
                .post(url)
                .header("apikey", &self.api_key)
                .json(&params);
            if let Some(token) = (self.token_provider)() {
                request = request.bearer_auth(token);
            }
            let response = request.send().await.map_err(|_| PartyTransportError::Network)?;
            let status = response.status().as_u16();
            let text = response.text().await.map_err(|_| PartyTransportError::Network)?;
            if !(200..300).contains(&status) {
                let code = serde_json::from_str::<Value>(&text)
                    .ok()
                    .and_then(|value| value.get("code").and_then(Value::as_str).map(str::to_owned));
                return Err(PartyTransportError::Rejected { status, code });
            }
            serde_json::from_str(&text).map_err(|_| PartyTransportError::InvalidResponse)
        })
    }
}

impl PartyIdentity {
    /// `PartyRepository.identity()` sanitizing (`PartyRepository.kt:643-652`).
    pub fn from_profile(
        device_id: impl Into<String>,
        display_name: Option<&str>,
        avatar_url: Option<&str>,
        avatar_color: Option<&str>,
        profile_index: Option<i32>,
    ) -> Self {
        let name = display_name
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.chars().take(40).collect())
            .unwrap_or_else(|| "Nuvio".to_owned());
        let avatar_url = avatar_url
            .filter(|value| value.starts_with("https://") && value.chars().count() <= 512)
            .map(str::to_owned);
        let avatar_color = avatar_color
            .filter(|value| {
                value.len() == 7
                    && value.starts_with('#')
                    && value[1..].chars().all(|character| character.is_ascii_hexdigit())
            })
            .map(str::to_owned);
        Self {
            device_id: device_id.into(),
            display_name: name,
            avatar_url,
            avatar_color,
            profile_index,
        }
    }
}

fn identity_params(identity: &PartyIdentity) -> Map<String, Value> {
    let mut params = Map::new();
    params.insert("p_device_id".into(), Value::String(identity.device_id.clone()));
    params.insert(
        "p_display_name".into(),
        Value::String(identity.display_name.clone()),
    );
    params.insert(
        "p_avatar_url".into(),
        identity
            .avatar_url
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    params.insert(
        "p_avatar_color".into(),
        identity
            .avatar_color
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    params
}

fn encode<T: serde::Serialize>(value: &T) -> Result<Value, PartyTransportError> {
    serde_json::to_value(value).map_err(|_| PartyTransportError::InvalidResponse)
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, PartyTransportError> {
    serde_json::from_value(value).map_err(|_| PartyTransportError::InvalidResponse)
}

async fn call_snapshot(
    rpc: &dyn PartyRpc,
    function: &str,
    params: Value,
) -> Result<PartySnapshot, PartyTransportError> {
    decode(rpc.rpc(function, params).await?)
}

/// `PartyApi.callWithProfile` (`PartyApi.kt:128-136`): retry without `p_profile_index` on
/// PostgREST `PGRST202` (older backend function signature).
async fn call_with_profile(
    rpc: &dyn PartyRpc,
    function: &str,
    profile_index: Option<i32>,
    mut params: Map<String, Value>,
) -> Result<PartySnapshot, PartyTransportError> {
    let Some(profile_index) = profile_index else {
        return call_snapshot(rpc, function, Value::Object(params)).await;
    };
    params.insert("p_profile_index".into(), Value::Number(profile_index.into()));
    match call_snapshot(rpc, function, Value::Object(params.clone())).await {
        Ok(snapshot) => Ok(snapshot),
        Err(PartyTransportError::Rejected { code: Some(code), .. }) if code == "PGRST202" => {
            params.remove("p_profile_index");
            call_snapshot(rpc, function, Value::Object(params)).await
        }
        Err(error) => Err(error),
    }
}

pub async fn create(
    rpc: &dyn PartyRpc,
    identity: &PartyIdentity,
    media: &PartyMedia,
    playback: Option<&PartyPlayback>,
) -> Result<PartySnapshot, PartyTransportError> {
    let mut params = identity_params(identity);
    params.insert("p_media".into(), encode(media)?);
    params.insert(
        "p_playback".into(),
        playback.map(encode).transpose()?.unwrap_or(Value::Null),
    );
    call_with_profile(rpc, "watch_party_create", identity.profile_index, params).await
}

pub async fn join(
    rpc: &dyn PartyRpc,
    code: &str,
    identity: &PartyIdentity,
) -> Result<PartySnapshot, PartyTransportError> {
    let mut params = identity_params(identity);
    params.insert("p_code".into(), Value::String(code.to_owned()));
    call_with_profile(rpc, "watch_party_join", identity.profile_index, params).await
}

pub async fn link_profile(
    rpc: &dyn PartyRpc,
    device_id: &str,
    profile_index: i32,
    member_id: Option<&str>,
) -> Result<PartySnapshot, PartyTransportError> {
    let mut params = Map::new();
    params.insert("p_device_id".into(), Value::String(device_id.to_owned()));
    params.insert("p_profile_index".into(), Value::Number(profile_index.into()));
    if let Some(member_id) = member_id {
        params.insert("p_member_id".into(), Value::String(member_id.to_owned()));
    }
    call_snapshot(rpc, "watch_party_link_profile", Value::Object(params)).await
}

pub async fn preview(rpc: &dyn PartyRpc, code: &str) -> Result<PartyPreview, PartyTransportError> {
    let params = json!({ "p_code": code });
    decode(rpc.rpc("watch_party_preview", params).await?)
}

pub async fn heartbeat(
    rpc: &dyn PartyRpc,
    party_id: &str,
    device_id: &str,
) -> Result<PartySnapshot, PartyTransportError> {
    call_snapshot(
        rpc,
        "watch_party_heartbeat",
        json!({ "p_party_id": party_id, "p_device_id": device_id }),
    )
    .await
}

pub async fn update(
    rpc: &dyn PartyRpc,
    party_id: &str,
    device_id: &str,
    media: Option<&PartyMedia>,
    playback: Option<&PartyPlayback>,
) -> Result<PartySnapshot, PartyTransportError> {
    let mut params = Map::new();
    params.insert("p_party_id".into(), Value::String(party_id.to_owned()));
    params.insert("p_device_id".into(), Value::String(device_id.to_owned()));
    if let Some(media) = media {
        params.insert("p_media".into(), encode(media)?);
    }
    if let Some(playback) = playback {
        params.insert("p_playback".into(), encode(playback)?);
    }
    call_snapshot(rpc, "watch_party_update", Value::Object(params)).await
}

pub async fn leave(
    rpc: &dyn PartyRpc,
    party_id: &str,
    device_id: &str,
) -> Result<PartySnapshot, PartyTransportError> {
    call_snapshot(
        rpc,
        "watch_party_leave",
        json!({ "p_party_id": party_id, "p_device_id": device_id }),
    )
    .await
}

pub async fn end(
    rpc: &dyn PartyRpc,
    party_id: &str,
    device_id: &str,
) -> Result<PartySnapshot, PartyTransportError> {
    call_snapshot(
        rpc,
        "watch_party_end",
        json!({ "p_party_id": party_id, "p_device_id": device_id }),
    )
    .await
}

pub async fn set_host_only(
    rpc: &dyn PartyRpc,
    party_id: &str,
    device_id: &str,
    host_only: bool,
) -> Result<PartySnapshot, PartyTransportError> {
    call_snapshot(
        rpc,
        "watch_party_set_host_only",
        json!({
            "p_party_id": party_id,
            "p_device_id": device_id,
            "p_host_only": host_only
        }),
    )
    .await
}

pub async fn remove_member(
    rpc: &dyn PartyRpc,
    party_id: &str,
    device_id: &str,
    member_id: &str,
) -> Result<PartySnapshot, PartyTransportError> {
    call_snapshot(
        rpc,
        "watch_party_remove_member",
        json!({
            "p_party_id": party_id,
            "p_device_id": device_id,
            "p_member_id": member_id
        }),
    )
    .await
}

pub async fn send_message(
    rpc: &dyn PartyRpc,
    party_id: &str,
    device_id: &str,
    body: &str,
    client_id: &str,
) -> Result<PartyChatSendResult, PartyTransportError> {
    let params = json!({
        "p_party_id": party_id,
        "p_device_id": device_id,
        "p_body": body,
        "p_client_id": client_id
    });
    decode(rpc.rpc("watch_party_send_message", params).await?)
}

pub async fn list_messages(
    rpc: &dyn PartyRpc,
    party_id: &str,
    device_id: &str,
    after: Option<i64>,
) -> Result<PartyChatHistory, PartyTransportError> {
    let mut params = Map::new();
    params.insert("p_party_id".into(), Value::String(party_id.to_owned()));
    params.insert("p_device_id".into(), Value::String(device_id.to_owned()));
    if let Some(after) = after {
        params.insert("p_after".into(), Value::Number(after.into()));
    }
    decode(
        rpc.rpc("watch_party_list_messages", Value::Object(params))
            .await?,
    )
}

fn scalar_i64(value: &Value) -> Result<i64, PartyTransportError> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|value| value as i64))
            .ok_or(PartyTransportError::InvalidResponse),
        Value::String(text) => text
            .trim()
            .parse::<i64>()
            .map_err(|_| PartyTransportError::InvalidResponse),
        _ => Err(PartyTransportError::InvalidResponse),
    }
}

fn scalar_bool(value: &Value) -> Result<bool, PartyTransportError> {
    match value {
        Value::Bool(value) => Ok(*value),
        Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(PartyTransportError::InvalidResponse),
        },
        _ => Err(PartyTransportError::InvalidResponse),
    }
}

pub async fn clock(rpc: &dyn PartyRpc) -> Result<i64, PartyTransportError> {
    let value = rpc.rpc("watch_party_clock", json!({})).await?;
    scalar_i64(&value)
}

pub async fn enabled(rpc: &dyn PartyRpc) -> Result<bool, PartyTransportError> {
    let value = rpc.rpc("watch_party_enabled", json!({})).await?;
    scalar_bool(&value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn identity() -> PartyIdentity {
        PartyIdentity::from_profile(
            "nuvio-mobile-fixture",
            Some("  Aju  "),
            Some("https://example.invalid/avatar.png"),
            Some("#48B461"),
            Some(1),
        )
    }

    #[tokio::test]
    async fn create_posts_identity_media_and_falls_back_without_profile_index() {
        let server = MockServer::start().await;
        let media = PartyMedia {
            kind: "movie".into(),
            meta_id: "tt1".into(),
            meta_type: "movie".into(),
            title: "Synthetic".into(),
            ..Default::default()
        };
        let mut with_profile = identity_params(&identity());
        with_profile.insert("p_profile_index".into(), json!(1));
        with_profile.insert("p_media".into(), serde_json::to_value(&media).unwrap());
        with_profile.insert("p_playback".into(), Value::Null);
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/watch_party_create"))
            .and(header("apikey", "fixture-key"))
            .and(header("authorization", "Bearer fixture-token"))
            .and(body_json(Value::Object(with_profile)))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({
                "code": "PGRST202",
                "message": "function not found"
            })))
            .with_priority(1)
            .mount(&server)
            .await;
        let mut without_profile = identity_params(&identity());
        without_profile.insert("p_media".into(), serde_json::to_value(&media).unwrap());
        without_profile.insert("p_playback".into(), Value::Null);
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/watch_party_create"))
            .and(body_json(Value::Object(without_profile)))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "party": {
                    "id": "p1", "code": "ABC234", "host_only": false,
                    "max_members": 3,
                    "media": { "type": "movie", "meta_id": "tt1", "meta_type": "movie", "title": "Synthetic" }
                },
                "members": [{ "id": "m1", "display_name": "Aju" }],
                "member_id": "m1",
                "server_time_ms": 5000,
                "ok": true
            })))
            .with_priority(2)
            .mount(&server)
            .await;
        let rpc = SupabasePartyRpc::new(
            server.uri(),
            "fixture-key",
            Arc::new(|| Some("fixture-token".into())),
        )
        .unwrap();
        let snapshot = create(&rpc, &identity(), &media, None).await.unwrap();
        assert_eq!(snapshot.member_id.as_deref(), Some("m1"));
        assert_eq!(snapshot.party.unwrap().id, "p1");
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].body_json::<Value>().unwrap()["p_profile_index"], 1);
        assert!(
            requests[1]
                .body_json::<Value>()
                .unwrap()
                .get("p_profile_index")
                .is_none()
        );
    }

    #[tokio::test]
    async fn preview_chat_scalars_and_host_actions_match_rpc_contract() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/watch_party_preview"))
            .and(body_json(json!({ "p_code": "ABC234" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "media": { "type": "movie", "meta_id": "tt1", "meta_type": "movie", "title": "T" },
                "members": 1, "max_members": 3
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/watch_party_clock"))
            .respond_with(ResponseTemplate::new(200).set_body_string("12345"))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/watch_party_enabled"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!(true)))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/watch_party_send_message"))
            .and(body_json(json!({
                "p_party_id": "p1", "p_device_id": "nuvio-mobile-fixture",
                "p_body": "hello", "p_client_id": "client-1"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "message": { "id": 3, "member_id": "m1", "name": "Aju", "body": "hello", "sent_at": 10 }
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/watch_party_list_messages"))
            .and(body_json(
                json!({ "p_party_id": "p1", "p_device_id": "nuvio-mobile-fixture" }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "messages": [] })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/watch_party_set_host_only"))
            .and(body_json(json!({
                "p_party_id": "p1", "p_device_id": "nuvio-mobile-fixture", "p_host_only": true
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
            .mount(&server)
            .await;
        let rpc = SupabasePartyRpc::new(
            server.uri(),
            "fixture-key",
            Arc::new(|| Some("fixture-token".into())),
        )
        .unwrap();
        assert_eq!(preview(&rpc, "ABC234").await.unwrap().members, 1);
        assert_eq!(clock(&rpc).await.unwrap(), 12_345);
        assert!(enabled(&rpc).await.unwrap());
        let sent = send_message(&rpc, "p1", "nuvio-mobile-fixture", "hello", "client-1")
            .await
            .unwrap();
        assert_eq!(sent.message.unwrap().id, 3);
        assert!(
            list_messages(&rpc, "p1", "nuvio-mobile-fixture", None)
                .await
                .unwrap()
                .messages
                .is_empty()
        );
        assert!(
            set_host_only(&rpc, "p1", "nuvio-mobile-fixture", true)
                .await
                .unwrap()
                .ok
                .unwrap()
        );
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn remaining_rpc_bodies_match_contract() {
        let server = MockServer::start().await;
        let mut join_body = identity_params(&identity());
        join_body.insert("p_code".into(), json!("ABC234"));
        join_body.insert("p_profile_index".into(), json!(1));
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/watch_party_join"))
            .and(body_json(Value::Object(join_body)))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/watch_party_link_profile"))
            .and(body_json(
                json!({ "p_device_id": "device", "p_profile_index": 2 }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/watch_party_link_profile"))
            .and(body_json(json!({
                "p_device_id": "device", "p_profile_index": 2, "p_member_id": "m1"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/watch_party_heartbeat"))
            .and(body_json(json!({ "p_party_id": "p1", "p_device_id": "device" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
            .mount(&server)
            .await;
        let playback = PartyPlayback {
            seq: 7,
            member_id: Some("m1".into()),
            paused: false,
            position_ms: 1234,
            rate: 1.0,
            at: 500,
            media_key: Some("movie|tt1||".into()),
            waiting: false,
        };
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/watch_party_update"))
            .and(body_json(json!({
                "p_party_id": "p1",
                "p_device_id": "device",
                "p_playback": serde_json::to_value(&playback).unwrap()
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
            .mount(&server)
            .await;
        for function in ["watch_party_leave", "watch_party_end"] {
            Mock::given(method("POST"))
                .and(path(format!("/rest/v1/rpc/{function}")))
                .and(body_json(json!({ "p_party_id": "p1", "p_device_id": "device" })))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
                .mount(&server)
                .await;
        }
        Mock::given(method("POST"))
            .and(path("/rest/v1/rpc/watch_party_remove_member"))
            .and(body_json(json!({
                "p_party_id": "p1", "p_device_id": "device", "p_member_id": "m2"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
            .mount(&server)
            .await;
        let rpc = SupabasePartyRpc::new(
            server.uri(),
            "fixture-key",
            Arc::new(|| Some("fixture-token".into())),
        )
        .unwrap();
        assert!(join(&rpc, "ABC234", &identity()).await.unwrap().ok.unwrap());
        assert!(link_profile(&rpc, "device", 2, None).await.unwrap().ok.unwrap());
        assert!(
            link_profile(&rpc, "device", 2, Some("m1"))
                .await
                .unwrap()
                .ok
                .unwrap()
        );
        assert!(heartbeat(&rpc, "p1", "device").await.unwrap().ok.unwrap());
        assert!(
            update(&rpc, "p1", "device", None, Some(&playback))
                .await
                .unwrap()
                .ok
                .unwrap()
        );
        assert!(leave(&rpc, "p1", "device").await.unwrap().ok.unwrap());
        assert!(end(&rpc, "p1", "device").await.unwrap().ok.unwrap());
        assert!(
            remove_member(&rpc, "p1", "device", "m2")
                .await
                .unwrap()
                .ok
                .unwrap()
        );
    }

    #[test]
    fn identity_sanitizes_name_avatar_and_color() {
        let identity = PartyIdentity::from_profile(
            "device",
            Some("   "),
            Some("http://example.invalid/avatar.png"),
            Some("#12abEF"),
            None,
        );
        assert_eq!(identity.display_name, "Nuvio");
        assert_eq!(identity.avatar_url, None);
        assert_eq!(identity.avatar_color.as_deref(), Some("#12abEF"));
        assert_eq!(
            PartyIdentity::from_profile("d", Some("x".repeat(50).as_str()), None, Some("red"), None)
                .display_name
                .chars()
                .count(),
            40
        );
    }
}
