//! Supabase Realtime / Phoenix channel transport (`PartyChannel.kt`).
//!
//! Parameters mirror supabase-kt 3.4.1 Realtime defaults (`Realtime.kt` `Config`: heartbeat 15 s,
//! reconnect delay 7 s, rejoin delay 2 s, max attempts 5, connect on subscribe, disconnect on no
//! subscriptions) and the only upstream overrides (`SupabaseProvider.kt:117-123`: custom realtime
//! URL from `SupabaseEndpointConfig`, reconnect delay 3 s, custom WebSocket factory). The private
//! channel join frame follows `RealtimeChannelImpl`/`RealtimeJoinPayload` (private=true,
//! broadcast ack/self=false, presence key + enabled, empty postgres_changes, access_token in join
//! payload when present, join `ref=null` without `join_ref`). It is kept behind [`PartyRealtime`]
//! and remains marked unverified against the real backend until an approved real check runs.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use futures::{SinkExt, StreamExt};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{MissedTickBehavior, sleep, sleep_until};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

use crate::api::PartyTransportError;
use crate::models::PartyPresence;

/// supabase-kt 3.4.1 `Realtime.Config.heartbeatInterval` default (15 s).
pub const PARTY_REALTIME_HEARTBEAT: Duration = Duration::from_secs(15);
/// supabase-kt `Realtime.Config.reconnectDelay` default is 7 s; `SupabaseProvider.kt:119` overrides to 3 s.
pub const PARTY_REALTIME_RECONNECT_DELAY: Duration = Duration::from_secs(3);
/// supabase-kt 3.4.1 `Realtime.Config.rejoinDelay` default (2 s).
pub const PARTY_REALTIME_REJOIN_DELAY: Duration = Duration::from_secs(2);
/// supabase-kt 3.4.1 `Realtime.Config.maxAttempts` default (5).
pub const PARTY_REALTIME_MAX_ATTEMPTS: u32 = 5;
/// supabase-kt 3.4.1 `Realtime.API_VERSION`.
pub const PARTY_REALTIME_API_VERSION: u32 = 1;
/// supabase-kt 3.4.1 `Realtime.Config` `vsn` query value (`RealtimeImpl.kt:268`).
pub const PARTY_REALTIME_VSN: &str = "1.0.0";

#[derive(Debug, Clone, PartialEq)]
pub enum PartyRealtimeEvent {
    Message {
        event: String,
        payload: Value,
    },
    Presence {
        joins: BTreeMap<String, PartyPresence>,
        leaves: BTreeMap<String, PartyPresence>,
    },
    Connected(bool),
}

#[derive(Debug, Clone, PartialEq)]
pub enum PartyRealtimeCommand {
    Send {
        event: String,
        payload: Value,
    },
    Track(PartyPresence),
    /// Mirrors supabase-kt `Realtime.setAuth` / channel `updateAuth` (`access_token` push).
    /// `None` resolves the configured token provider.
    UpdateAuth(Option<String>),
    Close,
}

pub struct PartyRealtimeHandle {
    pub events: UnboundedReceiver<PartyRealtimeEvent>,
    pub commands: UnboundedSender<PartyRealtimeCommand>,
}

/// Realtime seam: the mock server and the real Supabase Phoenix client implement the same trait.
pub trait PartyRealtime: Send + Sync {
    /// `presence_enabled` mirrors `PartyChannel.open` passing `onPresence` (main channel true,
    /// companion channel false), which controls `presence.enabled` in the join config.
    fn open<'a>(
        &'a self,
        party_id: &'a str,
        member_id: &'a str,
        presence_enabled: bool,
    ) -> Pin<Box<dyn Future<Output = Result<PartyRealtimeHandle, PartyTransportError>> + Send + 'a>>;
}

type TokenProvider = Arc<dyn Fn() -> Option<String> + Send + Sync>;

pub struct SupabasePartyRealtime {
    realtime_url: String,
    token_provider: TokenProvider,
    reconnect_delay: Duration,
    heartbeat_interval: Duration,
    rejoin_delay: Duration,
    max_attempts: u32,
}

impl SupabasePartyRealtime {
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        token_provider: TokenProvider,
    ) -> Result<Self, PartyTransportError> {
        Self::with_options(
            base_url,
            api_key,
            token_provider,
            PARTY_REALTIME_RECONNECT_DELAY,
            PARTY_REALTIME_HEARTBEAT,
            PARTY_REALTIME_REJOIN_DELAY,
            PARTY_REALTIME_MAX_ATTEMPTS,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn with_options(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        token_provider: TokenProvider,
        reconnect_delay: Duration,
        heartbeat_interval: Duration,
        rejoin_delay: Duration,
        max_attempts: u32,
    ) -> Result<Self, PartyTransportError> {
        let base = base_url.into().trim().trim_end_matches('/').to_owned();
        let mut parsed = reqwest::Url::parse(&base).map_err(|_| PartyTransportError::Configuration)?;
        if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
            return Err(PartyTransportError::Configuration);
        }
        let api_key = api_key.into();
        if api_key.trim().is_empty() {
            return Err(PartyTransportError::Configuration);
        }
        let socket_scheme = match parsed.scheme() {
            "https" => "wss",
            "http" => "ws",
            _ => return Err(PartyTransportError::Configuration),
        };
        parsed
            .set_scheme(socket_scheme)
            .map_err(|_| PartyTransportError::Configuration)?;
        // SupabaseProvider.kt:118 customUrl + RealtimeImpl.kt:226-246 adds `/websocket`,
        // `apikey`, `vsn=1.0.0`; `nuvio_realtime=1` comes from SupabaseEndpointConfig.kt:22.
        parsed.set_path("/realtime/v1/websocket");
        {
            let mut query = parsed.query_pairs_mut();
            query.append_pair("nuvio_realtime", "1");
            query.append_pair("apikey", &api_key);
            query.append_pair("vsn", PARTY_REALTIME_VSN);
        }
        Ok(Self {
            // The URL carries the publishable key; it is never logged or included in errors.
            realtime_url: parsed.to_string(),
            token_provider,
            reconnect_delay,
            heartbeat_interval,
            rejoin_delay,
            max_attempts: max_attempts.max(1),
        })
    }
}

impl PartyRealtime for SupabasePartyRealtime {
    fn open<'a>(
        &'a self,
        party_id: &'a str,
        member_id: &'a str,
        presence_enabled: bool,
    ) -> Pin<Box<dyn Future<Output = Result<PartyRealtimeHandle, PartyTransportError>> + Send + 'a>> {
        Box::pin(async move {
            if party_id.trim().is_empty() || member_id.trim().is_empty() {
                return Err(PartyTransportError::InvalidResponse);
            }
            let (events_tx, events) = unbounded_channel();
            let (commands, commands_rx) = unbounded_channel();
            let url = self.realtime_url.clone();
            let token_provider = Arc::clone(&self.token_provider);
            let options = ChannelOptions {
                reconnect_delay: self.reconnect_delay,
                heartbeat_interval: self.heartbeat_interval,
                rejoin_delay: self.rejoin_delay,
                max_attempts: self.max_attempts,
            };
            // RealtimeTopic.withChannelId (`watch-party:<id>` -> `realtime:watch-party:<id>`).
            let topic = format!("realtime:watch-party:{party_id}");
            let member_id = member_id.to_owned();
            tokio::spawn(async move {
                run_channel(
                    url,
                    topic,
                    member_id,
                    presence_enabled,
                    token_provider,
                    options,
                    events_tx,
                    commands_rx,
                )
                .await;
            });
            Ok(PartyRealtimeHandle { events, commands })
        })
    }
}

#[derive(Clone, Copy)]
struct ChannelOptions {
    reconnect_delay: Duration,
    heartbeat_interval: Duration,
    rejoin_delay: Duration,
    max_attempts: u32,
}

#[derive(Default)]
struct ChannelRuntime {
    subscribed: bool,
    unsubscribing: bool,
    join_attempt: u32,
    gave_up: bool,
    rejoin_at: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameOutcome {
    None,
    Joined,
    JoinFailed,
    ReplyOk,
    Closed,
}

fn next_ref(counter: &mut u64) -> String {
    *counter += 1;
    counter.to_string()
}

fn join_frame(topic: &str, member_id: &str, presence_enabled: bool, access_token: Option<&str>) -> Value {
    let mut payload = Map::new();
    payload.insert(
        "config".into(),
        json!({
            "broadcast": { "ack": false, "self": false },
            "presence": { "key": member_id, "enabled": presence_enabled },
            "postgres_changes": [],
            "private": true
        }),
    );
    if let Some(token) = access_token {
        payload.insert("access_token".into(), Value::String(token.to_owned()));
    }
    // RealtimeMessage has no join_ref field and serializes nullable ref explicitly.
    json!({
        "topic": topic,
        "event": "phx_join",
        "payload": Value::Object(payload),
        "ref": null
    })
}

fn heartbeat_frame(ref_id: &str) -> Value {
    json!({
        "topic": "phoenix",
        "event": "heartbeat",
        "payload": {},
        "ref": ref_id
    })
}

fn leave_frame(topic: &str) -> Value {
    json!({
        "topic": topic,
        "event": "phx_leave",
        "payload": {},
        "ref": null
    })
}

fn broadcast_frame(topic: &str, event: &str, payload: Value, ref_id: &str) -> Value {
    json!({
        "topic": topic,
        "event": "broadcast",
        "payload": {
            "type": "broadcast",
            "event": event,
            "payload": payload
        },
        "ref": ref_id
    })
}

fn presence_frame(topic: &str, presence: PartyPresence, ref_id: &str) -> Value {
    json!({
        "topic": topic,
        "event": "presence",
        "payload": {
            "type": "presence",
            "event": "track",
            "payload": presence
        },
        "ref": ref_id
    })
}

fn auth_frame(topic: &str, token: Option<&str>, ref_id: &str) -> Value {
    json!({
        "topic": topic,
        "event": "access_token",
        "payload": { "access_token": token },
        "ref": ref_id
    })
}

/// Mirrors `Realtime.setAuth` (`RealtimeImpl.kt:170-183`): JWT `exp` must exist and must not be
/// negative (expired); otherwise the token is not pushed to realtime.
fn token_acceptable_for_realtime(token: &str) -> bool {
    let mut parts = token.split('.');
    let (Some(_header), Some(payload), Some(_signature)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }
    let Ok(decoded) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload) else {
        return false;
    };
    let Ok(payload) = serde_json::from_slice::<Value>(&decoded) else {
        return false;
    };
    let Some(exp) = payload.get("exp").and_then(Value::as_i64) else {
        return false;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    exp >= now
}

/// Opens the socket with the app's User-Agent, which `SupabaseProvider` adds to every request
/// of the client that Realtime connects with (upstream PR #1517).
async fn connect_socket(
    url: &str,
) -> Result<
    (
        tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
        tokio_tungstenite::tungstenite::handshake::client::Response,
    ),
    tokio_tungstenite::tungstenite::Error,
> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::http::header::{HeaderValue, USER_AGENT};

    let mut request = url.into_client_request()?;
    if let Ok(agent) = HeaderValue::from_str(&nuvio_core::app_user_agent::app_user_agent()) {
        request.headers_mut().insert(USER_AGENT, agent);
    }
    connect_async(request).await
}

async fn send_json(
    socket: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    value: Value,
) -> Result<(), ()> {
    socket
        .send(Message::Text(value.to_string().into()))
        .await
        .map_err(|_| ())
}

/// `Presence.deserialize` (`PresenceAction.kt:39-49`): the tracked state is the first `metas`
/// entry minus `phx_ref`; `PartyPresence` ignores the unknown `phx_ref` key.
fn presence_from_meta(key: &str, entry: &Value) -> Option<PartyPresence> {
    let meta = entry
        .get("metas")
        .and_then(Value::as_array)
        .and_then(|values| values.first())
        .unwrap_or(entry);
    let mut presence: PartyPresence = serde_json::from_value(meta.clone()).unwrap_or_default();
    if presence.member_id.is_empty() {
        presence.member_id = key.to_owned();
    }
    Some(presence)
}

fn presence_map(value: Option<&Value>) -> BTreeMap<String, PartyPresence> {
    let mut result = BTreeMap::new();
    let Some(Value::Object(map)) = value else {
        return result;
    };
    for (key, entry) in map {
        if let Some(presence) = presence_from_meta(key, entry) {
            result.insert(key.clone(), presence);
        }
    }
    result
}

fn handle_incoming_frame(
    text: &str,
    unanswered_heartbeat: &mut Option<String>,
    events_tx: &UnboundedSender<PartyRealtimeEvent>,
) -> Result<FrameOutcome, ()> {
    let value: Value = serde_json::from_str(text).map_err(|_| ())?;
    let event = value.get("event").and_then(Value::as_str).unwrap_or("");
    let payload = value.get("payload").cloned().unwrap_or(Value::Null);
    let value_ref = value.get("ref").and_then(Value::as_str);
    // RealtimeImpl.onMessage checks the shared heartbeat ref before dispatching to a channel.
    if let Some(ref_id) = value_ref
        && unanswered_heartbeat.as_deref() == Some(ref_id)
    {
        *unanswered_heartbeat = None;
        return Ok(FrameOutcome::None);
    }
    match event {
        "phx_reply" => {
            let status = payload.get("status").and_then(Value::as_str).unwrap_or("");
            if status == "error" {
                return Ok(FrameOutcome::JoinFailed);
            }
            if status == "ok" {
                // RPostgresServerChangesEvent requires response.postgres_changes for a join ack;
                // RSystemReplyEvent only changes status while unsubscribing (ReplyOk).
                let has_postgres_changes = payload
                    .get("response")
                    .and_then(Value::as_object)
                    .is_some_and(|response| response.contains_key("postgres_changes"));
                return Ok(if has_postgres_changes {
                    FrameOutcome::Joined
                } else {
                    FrameOutcome::ReplyOk
                });
            }
            Ok(FrameOutcome::None)
        }
        "system" => match payload.get("status").and_then(Value::as_str) {
            Some("ok") => Ok(FrameOutcome::Joined),
            Some("error") => Ok(FrameOutcome::JoinFailed),
            // RTokenExpiredEvent only logs; other system messages are ignored.
            _ => Ok(FrameOutcome::None),
        },
        "phx_error" => Ok(FrameOutcome::JoinFailed),
        "phx_close" => Ok(FrameOutcome::Closed),
        "presence_state" => {
            // RPresenceStateEvent triggers joins only; supabase-kt does not synthesize leaves.
            let joins = presence_map(Some(&payload));
            let _ = events_tx.send(PartyRealtimeEvent::Presence {
                joins,
                leaves: BTreeMap::new(),
            });
            Ok(FrameOutcome::None)
        }
        "presence_diff" => {
            let joins = presence_map(payload.get("joins"));
            let leaves = presence_map(payload.get("leaves"));
            let _ = events_tx.send(PartyRealtimeEvent::Presence { joins, leaves });
            Ok(FrameOutcome::None)
        }
        "broadcast" => {
            let name = payload
                .get("event")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if !name.is_empty() {
                let body = payload.get("payload").cloned().unwrap_or(Value::Null);
                let _ = events_tx.send(PartyRealtimeEvent::Message {
                    event: name,
                    payload: body,
                });
            }
            Ok(FrameOutcome::None)
        }
        _ => {
            if payload.get("status").and_then(Value::as_str) == Some("error") {
                return Ok(FrameOutcome::JoinFailed);
            }
            // Some gateways deliver the broadcast event name directly.
            if !event.is_empty()
                && !event.starts_with("phx_")
                && !matches!(event, "presence_state" | "presence_diff" | "system")
            {
                let _ = events_tx.send(PartyRealtimeEvent::Message {
                    event: event.to_owned(),
                    payload,
                });
            }
            Ok(FrameOutcome::None)
        }
    }
}

fn set_subscribed(
    runtime: &mut ChannelRuntime,
    subscribed: bool,
    events_tx: &UnboundedSender<PartyRealtimeEvent>,
) {
    if runtime.subscribed != subscribed {
        runtime.subscribed = subscribed;
        let _ = events_tx.send(PartyRealtimeEvent::Connected(subscribed));
    }
}

fn handle_channel_error(
    runtime: &mut ChannelRuntime,
    options: &ChannelOptions,
    events_tx: &UnboundedSender<PartyRealtimeEvent>,
) {
    if runtime.gave_up {
        return;
    }
    runtime.join_attempt = runtime.join_attempt.saturating_add(1);
    if runtime.join_attempt >= options.max_attempts {
        runtime.gave_up = true;
        runtime.rejoin_at = None;
        runtime.unsubscribing = false;
        set_subscribed(runtime, false, events_tx);
        return;
    }
    if runtime.rejoin_at.is_none() {
        runtime.rejoin_at = Some(Instant::now() + options.rejoin_delay);
    }
}

async fn send_join(
    socket: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    topic: &str,
    member_id: &str,
    presence_enabled: bool,
    token_provider: &TokenProvider,
    fallback_token: Option<&str>,
) -> Result<(), ()> {
    let token = (token_provider)().or_else(|| fallback_token.map(str::to_owned));
    let frame = join_frame(topic, member_id, presence_enabled, token.as_deref());
    send_json(socket, frame).await
}

#[allow(clippy::too_many_arguments)]
async fn run_channel(
    url: String,
    topic: String,
    member_id: String,
    presence_enabled: bool,
    token_provider: TokenProvider,
    options: ChannelOptions,
    events_tx: UnboundedSender<PartyRealtimeEvent>,
    mut commands_rx: UnboundedReceiver<PartyRealtimeCommand>,
) {
    let mut ref_counter = 0u64;
    let mut unanswered_heartbeat: Option<String> = None;
    let mut fallback_token: Option<String> = None;
    let mut runtime = ChannelRuntime::default();
    // PartyChannel collects the StateFlow immediately: initial UNSUBSCRIBED -> false.
    let _ = events_tx.send(PartyRealtimeEvent::Connected(false));
    'connection: loop {
        match connect_socket(url.as_str()).await {
            Ok((mut socket, _)) => {
                // RealtimeSocketFactory.create replays an unanswered heartbeat on the new socket.
                if let Some(heartbeat_ref) = unanswered_heartbeat.clone() {
                    let _ = send_json(&mut socket, heartbeat_frame(&heartbeat_ref)).await;
                }
                // Realtime rejoinChannels/subscribe sets channel status SUBSCRIBING before join.
                set_subscribed(&mut runtime, false, &events_tx);
                runtime.unsubscribing = false;
                runtime.rejoin_at = None;
                runtime.gave_up = false;
                if send_join(
                    &mut socket,
                    &topic,
                    &member_id,
                    presence_enabled,
                    &token_provider,
                    fallback_token.as_deref(),
                )
                .await
                .is_err()
                {
                    sleep(options.reconnect_delay).await;
                    continue 'connection;
                }
                let mut heartbeat = tokio::time::interval(options.heartbeat_interval);
                heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
                heartbeat.tick().await;
                loop {
                    tokio::select! {
                        command = commands_rx.recv() => {
                            match command {
                                None | Some(PartyRealtimeCommand::Close) => {
                                    let _ = socket.close(None).await;
                                    return;
                                }
                                Some(PartyRealtimeCommand::UpdateAuth(token)) => {
                                    let resolved = token.or_else(|| (token_provider)());
                                    let Some(token) = resolved else {
                                        continue;
                                    };
                                    if !token_acceptable_for_realtime(&token) {
                                        continue;
                                    }
                                    fallback_token = Some(token.clone());
                                    if runtime.subscribed {
                                        let ref_id = next_ref(&mut ref_counter);
                                        if send_json(
                                            &mut socket,
                                            auth_frame(&topic, Some(&token), &ref_id),
                                        )
                                        .await
                                        .is_err()
                                        {
                                            break;
                                        }
                                    }
                                }
                                Some(PartyRealtimeCommand::Send { event, payload })
                                    if runtime.subscribed =>
                                {
                                    let ref_id = next_ref(&mut ref_counter);
                                    let frame = broadcast_frame(&topic, &event, payload, &ref_id);
                                    if send_json(&mut socket, frame).await.is_err() {
                                        break;
                                    }
                                }
                                Some(PartyRealtimeCommand::Track(presence))
                                    if runtime.subscribed =>
                                {
                                    let ref_id = next_ref(&mut ref_counter);
                                    let frame = presence_frame(&topic, presence, &ref_id);
                                    if send_json(&mut socket, frame).await.is_err() {
                                        break;
                                    }
                                }
                                Some(_) => {
                                    // `PartyChannel.send/track` are no-ops before SUBSCRIBED;
                                    // `updateAuth` is only pushed for SUBSCRIBED channels.
                                }
                            }
                        }
                        message = socket.next() => {
                            match message {
                                Some(Ok(Message::Text(text))) => {
                                    match handle_incoming_frame(&text, &mut unanswered_heartbeat, &events_tx) {
                                        Ok(FrameOutcome::None) => {}
                                        Ok(FrameOutcome::Joined) => {
                                            if runtime.unsubscribing {
                                                runtime.unsubscribing = false;
                                                if send_join(
                                                    &mut socket,
                                                    &topic,
                                                    &member_id,
                                                    presence_enabled,
                                                    &token_provider,
                                                    fallback_token.as_deref(),
                                                )
                                                .await
                                                .is_err()
                                                {
                                                    break;
                                                }
                                            } else {
                                                runtime.gave_up = false;
                                                runtime.join_attempt = 0;
                                                set_subscribed(&mut runtime, true, &events_tx);
                                            }
                                        }
                                        Ok(FrameOutcome::ReplyOk) => {
                                            if runtime.unsubscribing {
                                                // RSystemReplyEvent: UNSUBSCRIBING -> UNSUBSCRIBED,
                                                // then resubscribe sends a fresh phx_join.
                                                runtime.unsubscribing = false;
                                                set_subscribed(&mut runtime, false, &events_tx);
                                                if send_join(
                                                    &mut socket,
                                                    &topic,
                                                    &member_id,
                                                    presence_enabled,
                                                    &token_provider,
                                                    fallback_token.as_deref(),
                                                )
                                                .await
                                                .is_err()
                                                {
                                                    break;
                                                }
                                            }
                                        }
                                        Ok(FrameOutcome::JoinFailed) => {
                                            handle_channel_error(&mut runtime, &options, &events_tx);
                                        }
                                        Ok(FrameOutcome::Closed) => {
                                            if runtime.unsubscribing {
                                                runtime.unsubscribing = false;
                                                set_subscribed(&mut runtime, false, &events_tx);
                                                if send_join(
                                                    &mut socket,
                                                    &topic,
                                                    &member_id,
                                                    presence_enabled,
                                                    &token_provider,
                                                    fallback_token.as_deref(),
                                                )
                                                .await
                                                .is_err()
                                                {
                                                    break;
                                                }
                                            } else {
                                                runtime.gave_up = true;
                                                runtime.rejoin_at = None;
                                                set_subscribed(&mut runtime, false, &events_tx);
                                            }
                                        }
                                        Err(()) => {}
                                    }
                                }
                                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                                _ => {}
                            }
                        }
                        _ = async {
                            match runtime.rejoin_at {
                                Some(deadline) => sleep_until(tokio::time::Instant::from_std(deadline)).await,
                                None => std::future::pending::<()>().await,
                            }
                        }, if runtime.rejoin_at.is_some() => {
                            // RErrorEvent.scheduleRejoin -> resubscribe: delay(rejoinDelay),
                            // unsubscribe (phx_leave), wait UNSUBSCRIBED, then subscribe again.
                            runtime.rejoin_at = None;
                            if runtime.gave_up {
                                continue;
                            }
                            set_subscribed(&mut runtime, false, &events_tx);
                            runtime.unsubscribing = true;
                            if send_json(&mut socket, leave_frame(&topic)).await.is_err() {
                                break;
                            }
                        }
                        _ = heartbeat.tick(), if !runtime.gave_up => {
                            // RealtimeImpl.sendHeartbeat: an unanswered heartbeat means timeout;
                            // reset refs and reconnect after reconnectDelay.
                            if unanswered_heartbeat.is_some() {
                                ref_counter = 0;
                                break;
                            }
                            let heartbeat_ref = next_ref(&mut ref_counter);
                            unanswered_heartbeat = Some(heartbeat_ref.clone());
                            if send_json(&mut socket, heartbeat_frame(&heartbeat_ref)).await.is_err() {
                                break;
                            }
                        }
                    }
                }
                sleep(options.reconnect_delay).await;
            }
            Err(_) => {
                sleep(options.reconnect_delay).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use futures::{SinkExt, StreamExt};
    use std::collections::HashMap;
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_hdr_async;
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

    use super::*;

    async fn next_text(socket: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>) -> Value {
        loop {
            match socket.next().await.unwrap().unwrap() {
                Message::Text(text) => return serde_json::from_str(&text).unwrap(),
                _ => continue,
            }
        }
    }

    fn synthetic_jwt(exp: i64) -> String {
        let header = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("{\"alg\":\"HS256\"}");
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&json!({ "exp": exp })).unwrap());
        format!("{header}.{payload}.fixture-signature")
    }

    fn future_exp() -> i64 {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64 + 3600
    }

    fn token_provider(token: Option<String>) -> TokenProvider {
        Arc::new(move || token.clone())
    }

    async fn accept_with_query(
        listener: &TcpListener,
    ) -> (
        tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
        HashMap<String, String>,
    ) {
        let (stream, _) = listener.accept().await.unwrap();
        let mut query = HashMap::new();
        let mut path = String::new();
        let mut agent = None;
        let socket = accept_hdr_async(stream, |request: &Request, response: Response| {
            path = request.uri().path().to_owned();
            agent = request
                .headers()
                .get("user-agent")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            if let Some(raw_query) = request.uri().query() {
                for (key, value) in reqwest::Url::parse(&format!("http://fixture/?{raw_query}"))
                    .unwrap()
                    .query_pairs()
                {
                    query.insert(key.into_owned(), value.into_owned());
                }
            }
            Ok(response)
        })
        .await
        .unwrap();
        assert_eq!(path, "/realtime/v1/websocket");
        assert_eq!(agent, Some(nuvio_core::app_user_agent::app_user_agent()));
        (socket, query)
    }

    #[test]
    fn join_frame_and_tokens_match_supabase_kt_3_4_1() {
        let with_token = join_frame(
            "realtime:watch-party:party-1",
            "member-1",
            true,
            Some("fixture-token"),
        );
        assert!(with_token.get("join_ref").is_none());
        assert!(with_token["ref"].is_null());
        assert_eq!(with_token["payload"]["config"]["private"], true);
        assert_eq!(with_token["payload"]["config"]["broadcast"]["ack"], false);
        assert_eq!(with_token["payload"]["config"]["broadcast"]["self"], false);
        assert_eq!(with_token["payload"]["config"]["presence"]["key"], "member-1");
        assert_eq!(with_token["payload"]["config"]["presence"]["enabled"], true);
        assert_eq!(with_token["payload"]["config"]["postgres_changes"], json!([]));
        assert_eq!(with_token["payload"]["access_token"], "fixture-token");

        let no_token = join_frame("realtime:watch-party:party-1", "member-1", false, None);
        assert_eq!(no_token["payload"]["config"]["presence"]["enabled"], false);
        assert!(no_token["payload"].get("access_token").is_none());

        let broadcast = broadcast_frame("topic", "state", json!({ "seq": 1 }), "7");
        assert_eq!(broadcast["event"], "broadcast");
        assert_eq!(broadcast["payload"]["type"], "broadcast");
        assert_eq!(broadcast["payload"]["event"], "state");
        assert_eq!(broadcast["payload"]["payload"]["seq"], 1);
        assert_eq!(broadcast["ref"], "7");
        assert!(broadcast.get("join_ref").is_none());

        let track = presence_frame(
            "topic",
            PartyPresence {
                member_id: "m1".into(),
                status: crate::PartyMemberStatus::Ready,
                media_key: None,
                behind_ms: None,
            },
            "8",
        );
        assert_eq!(track["event"], "presence");
        assert_eq!(track["payload"]["type"], "presence");
        assert_eq!(track["payload"]["event"], "track");
        assert_eq!(track["payload"]["payload"]["member_id"], "m1");
        assert!(track.get("join_ref").is_none());

        let auth = auth_frame("topic", Some("fixture-jwt"), "9");
        assert_eq!(auth["event"], "access_token");
        assert_eq!(auth["payload"]["access_token"], "fixture-jwt");
        assert!(auth.get("join_ref").is_none());

        assert!(token_acceptable_for_realtime(&synthetic_jwt(future_exp())));
        assert!(!token_acceptable_for_realtime(&synthetic_jwt(1)));
        assert!(!token_acceptable_for_realtime("not-a-jwt"));
    }

    #[tokio::test]
    async fn phoenix_client_joins_privately_handles_events_and_reconnects() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let client = SupabasePartyRealtime::with_options(
            format!("http://{addr}"),
            "fixture-key",
            token_provider(Some("fixture-token".into())),
            Duration::from_millis(40),
            Duration::from_millis(500),
            Duration::from_millis(20),
            5,
        )
        .unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, query) = accept_with_query(&listener).await;
            assert_eq!(query.get("nuvio_realtime").map(String::as_str), Some("1"));
            assert_eq!(query.get("apikey").map(String::as_str), Some("fixture-key"));
            assert_eq!(query.get("vsn").map(String::as_str), Some("1.0.0"));
            let join = next_text(&mut socket).await;
            assert_eq!(join["topic"], "realtime:watch-party:party-1");
            assert_eq!(join["event"], "phx_join");
            assert!(join.get("join_ref").is_none());
            assert!(join["ref"].is_null());
            assert_eq!(join["payload"]["config"]["private"], true);
            assert_eq!(join["payload"]["config"]["broadcast"]["ack"], false);
            assert_eq!(join["payload"]["config"]["broadcast"]["self"], false);
            assert_eq!(join["payload"]["config"]["presence"]["key"], "member-1");
            assert_eq!(join["payload"]["config"]["presence"]["enabled"], true);
            assert_eq!(join["payload"]["config"]["postgres_changes"], json!([]));
            assert_eq!(join["payload"]["access_token"], "fixture-token");
            socket
                .send(Message::Text(
                    json!({
                        "topic": "realtime:watch-party:party-1",
                        "event": "phx_reply",
                        "payload": { "status": "ok", "response": { "postgres_changes": [] } },
                        "ref": null
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            socket
                .send(Message::Text(
                    json!({
                        "topic": "realtime:watch-party:party-1",
                        "event": "presence_state",
                        "payload": {
                            "member-2": { "metas": [{ "member_id": "member-2", "status": "ready", "media_key": "movie|tt1||", "phx_ref": "ref-2" }] }
                        }
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            socket
                .send(Message::Text(
                    json!({
                        "topic": "realtime:watch-party:party-1",
                        "event": "broadcast",
                        "payload": {
                            "type": "broadcast",
                            "event": "state",
                            "payload": { "seq": 2, "paused": false, "position_ms": 100, "rate": 1.0, "at": 5 }
                        }
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            let mut saw_track = false;
            let mut saw_broadcast = false;
            while !(saw_track && saw_broadcast) {
                let frame = next_text(&mut socket).await;
                if frame["event"] == "presence" {
                    assert_eq!(frame["payload"]["type"], "presence");
                    assert_eq!(frame["payload"]["event"], "track");
                    assert!(frame["ref"].is_string());
                    assert!(frame.get("join_ref").is_none());
                    saw_track = true;
                } else if frame["event"] == "broadcast" {
                    assert_eq!(frame["payload"]["type"], "broadcast");
                    assert_eq!(frame["payload"]["event"], "state");
                    assert!(frame["ref"].is_string());
                    assert!(frame.get("join_ref").is_none());
                    saw_broadcast = true;
                }
            }
            drop(socket);
            let (mut socket, _) = accept_with_query(&listener).await;
            let join = next_text(&mut socket).await;
            assert_eq!(join["event"], "phx_join");
            assert!(join["ref"].is_null());
            socket
                .send(Message::Text(
                    json!({
                        "topic": "realtime:watch-party:party-1",
                        "event": "phx_reply",
                        "payload": { "status": "ok", "response": { "postgres_changes": [] } },
                        "ref": null
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            let _ = socket.next().await;
        });
        let mut handle = client.open("party-1", "member-1", true).await.unwrap();
        let mut connected = false;
        let mut saw_presence = false;
        let mut saw_message = false;
        let mut reconnected = false;
        let mut sent_track = false;
        let mut sent_broadcast = false;
        while !(saw_message && reconnected) {
            match tokio::time::timeout(Duration::from_secs(3), handle.events.recv())
                .await
                .ok()
                .flatten()
            {
                Some(PartyRealtimeEvent::Connected(true)) => {
                    if connected {
                        reconnected = true;
                    }
                    connected = true;
                    if !sent_track {
                        handle
                            .commands
                            .send(PartyRealtimeCommand::Track(PartyPresence {
                                member_id: "member-1".into(),
                                status: crate::PartyMemberStatus::Ready,
                                media_key: Some("movie|tt1||".into()),
                                behind_ms: None,
                            }))
                            .unwrap();
                        handle
                            .commands
                            .send(PartyRealtimeCommand::Send {
                                event: "state".into(),
                                payload: json!({ "seq": 1, "paused": false, "position_ms": 1, "rate": 1.0, "at": 1 }),
                            })
                            .unwrap();
                        sent_track = true;
                        sent_broadcast = true;
                    }
                }
                Some(PartyRealtimeEvent::Presence { joins, .. }) if !saw_presence => {
                    assert_eq!(joins["member-2"].status, crate::PartyMemberStatus::Ready);
                    saw_presence = true;
                }
                Some(PartyRealtimeEvent::Message { event, payload }) => {
                    assert_eq!(event, "state");
                    assert_eq!(payload["seq"], 2);
                    saw_message = true;
                }
                Some(PartyRealtimeEvent::Connected(false)) => {}
                None => break,
                _ => {}
            }
        }
        assert!(connected && saw_presence && saw_message && reconnected);
        assert!(sent_track && sent_broadcast);
        handle.commands.send(PartyRealtimeCommand::Close).unwrap();
        let _ = server.await;
    }

    #[tokio::test]
    async fn access_token_push_and_error_rejoin_attempts_match_supabase_kt() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let token1 = synthetic_jwt(future_exp());
        let token2 = synthetic_jwt(future_exp() + 10);
        let expired = synthetic_jwt(1);
        let token_for_provider = token1.clone();
        let client = SupabasePartyRealtime::with_options(
            format!("http://{addr}"),
            "fixture-key",
            token_provider(Some(token_for_provider)),
            Duration::from_millis(40),
            Duration::from_millis(5_000),
            Duration::from_millis(30),
            2,
        )
        .unwrap();
        let token2_for_server = token2.clone();
        let server = tokio::spawn(async move {
            let (mut socket, _) = accept_with_query(&listener).await;
            let join = next_text(&mut socket).await;
            assert_eq!(join["payload"]["access_token"], token1);
            socket
                .send(Message::Text(
                    json!({
                        "topic": "realtime:watch-party:party-1",
                        "event": "phx_reply",
                        "payload": { "status": "ok", "response": { "postgres_changes": [] } },
                        "ref": null
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            // Expired token is ignored; valid refreshed token pushes access_token with ref.
            let frame = next_text(&mut socket).await;
            assert_eq!(frame["event"], "access_token");
            assert_eq!(frame["payload"]["access_token"], token2_for_server);
            assert!(frame["ref"].is_string());
            assert!(frame.get("join_ref").is_none());
            // First phx_error schedules a rejoin after rejoinDelay: phx_leave, reply ok, phx_join.
            socket
                .send(Message::Text(
                    json!({
                        "topic": "realtime:watch-party:party-1",
                        "event": "phx_error",
                        "payload": {}
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            let leave = next_text(&mut socket).await;
            assert_eq!(leave["event"], "phx_leave");
            assert_eq!(leave["payload"], json!({}));
            assert!(leave["ref"].is_null());
            assert!(leave.get("join_ref").is_none());
            socket
                .send(Message::Text(
                    json!({
                        "topic": "realtime:watch-party:party-1",
                        "event": "phx_reply",
                        "payload": { "status": "ok", "response": {} },
                        "ref": null
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            let rejoin = next_text(&mut socket).await;
            assert_eq!(rejoin["event"], "phx_join");
            assert_eq!(rejoin["payload"]["access_token"], token1);
            // Second consecutive failure reaches maxAttempts=2 and gives up (no third join).
            socket
                .send(Message::Text(
                    json!({
                        "topic": "realtime:watch-party:party-1",
                        "event": "phx_reply",
                        "payload": { "status": "error", "response": {} },
                        "ref": null
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            // No leave/join expected; wait for close.
            while let Some(Ok(message)) = socket.next().await {
                if matches!(message, Message::Close(_)) {
                    break;
                }
            }
        });
        let mut handle = client.open("party-1", "member-1", true).await.unwrap();
        let connected = wait_connected(&mut handle.events).await;
        assert!(connected);
        handle
            .commands
            .send(PartyRealtimeCommand::UpdateAuth(Some(expired)))
            .unwrap();
        handle
            .commands
            .send(PartyRealtimeCommand::UpdateAuth(Some(token2)))
            .unwrap();
        // Initial connected true, then error rejoin flow never reaches true again.
        let mut saw_false_after_error = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, handle.events.recv()).await {
                Ok(Some(PartyRealtimeEvent::Connected(false))) => {
                    saw_false_after_error = true;
                    break;
                }
                Ok(Some(_)) => {}
                _ => break,
            }
        }
        assert!(saw_false_after_error);
        // Give the give-up path a moment; no Connected(true) must arrive.
        assert!(
            tokio::time::timeout(Duration::from_millis(120), handle.events.recv())
                .await
                .ok()
                .flatten()
                .is_none_or(|event| !matches!(event, PartyRealtimeEvent::Connected(true)))
        );
        let _ = handle.commands.send(PartyRealtimeCommand::Close);
        let _ = server.await;
    }

    async fn wait_connected(events: &mut UnboundedReceiver<PartyRealtimeEvent>) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return false;
            }
            match tokio::time::timeout(remaining, events.recv()).await {
                Ok(Some(PartyRealtimeEvent::Connected(value))) if value => return true,
                Ok(Some(_)) => {}
                _ => return false,
            }
        }
    }

    #[tokio::test]
    async fn unanswered_heartbeat_reconnects_and_replays_heartbeat() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let client = SupabasePartyRealtime::with_options(
            format!("http://{addr}"),
            "fixture-key",
            token_provider(Some("fixture-token".into())),
            Duration::from_millis(30),
            // The replay and rejoin are consecutive small TCP frames. Keep this fixture above
            // Linux's ~40 ms delayed ACK window so that a real loopback socket can deliver both
            // before the next tick.
            Duration::from_millis(250),
            Duration::from_millis(20),
            5,
        )
        .unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = accept_with_query(&listener).await;
            let join = next_text(&mut socket).await;
            assert_eq!(join["event"], "phx_join");
            socket
                .send(Message::Text(
                    json!({
                        "topic": "realtime:watch-party:party-1",
                        "event": "phx_reply",
                        "payload": { "status": "ok", "response": { "postgres_changes": [] } },
                        "ref": null
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            let heartbeat = next_text(&mut socket).await;
            assert_eq!(heartbeat["topic"], "phoenix");
            assert_eq!(heartbeat["event"], "heartbeat");
            assert!(heartbeat["ref"].is_string());
            let heartbeat_ref = heartbeat["ref"].as_str().unwrap().to_owned();
            // Do not answer; next heartbeat tick triggers reconnect and replays the heartbeat.
            drop(socket);
            let (mut socket, _) = accept_with_query(&listener).await;
            let replay = next_text(&mut socket).await;
            assert_eq!(replay["event"], "heartbeat");
            assert_eq!(replay["ref"], heartbeat_ref);
            let join = next_text(&mut socket).await;
            assert_eq!(join["event"], "phx_join");
            // Reply to heartbeat so the next interval does not time out immediately.
            socket
                .send(Message::Text(
                    json!({
                        "topic": "phoenix",
                        "event": "phx_reply",
                        "payload": { "status": "ok", "response": {} },
                        "ref": heartbeat_ref
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            socket
                .send(Message::Text(
                    json!({
                        "topic": "realtime:watch-party:party-1",
                        "event": "phx_reply",
                        "payload": { "status": "ok", "response": { "postgres_changes": [] } },
                        "ref": null
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            let _ = socket.next().await;
        });
        let mut handle = client.open("party-1", "member-1", true).await.unwrap();
        assert!(wait_connected(&mut handle.events).await);
        assert!(wait_connected(&mut handle.events).await);
        let _ = handle.commands.send(PartyRealtimeCommand::Close);
        let _ = server.await;
    }
}
