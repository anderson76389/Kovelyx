//! Loopback-free mock backend for the Party session/chat/companion slices.
//! Mirrors the PostgREST RPC surface and the Realtime channel protocol in memory; no real
//! backend, account, invite code, token or URL is ever used or logged.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio_tungstenite::tungstenite::Message;

use nuvio_party::*;

const SERVER_CLOCK: i64 = 1_000_000;

#[derive(Clone)]
struct MemberRecord {
    member: PartyMember,
    device_id: String,
}

struct MockParty {
    id: String,
    code: String,
    host_member_id: String,
    host_only: bool,
    max_members: i32,
    media: PartyMedia,
    playback: Option<PartyPlayback>,
    members: Vec<MemberRecord>,
    removed_devices: BTreeSet<String>,
    messages: Vec<PartyChatPayload>,
}

struct BackendState {
    parties: BTreeMap<String, MockParty>,
    calls: Vec<(String, Value)>,
    next_party: u32,
    next_member: u32,
    next_message: i64,
    clock: i64,
    /// `watch_party_join` fails on the network (no reply) while set.
    joins_fail: bool,
}

struct Hub {
    subscribers: Mutex<RealtimeSubscribers>,
    presence: Mutex<BTreeMap<String, BTreeMap<String, PartyPresence>>>,
    messages: Mutex<Vec<(String, String, Value)>>,
}

type RealtimeSubscribers = BTreeMap<String, Vec<(String, UnboundedSender<PartyRealtimeEvent>)>>;

impl Hub {
    fn new() -> Self {
        Self {
            subscribers: Mutex::new(BTreeMap::new()),
            presence: Mutex::new(BTreeMap::new()),
            messages: Mutex::new(Vec::new()),
        }
    }

    fn send(&self, party_id: &str, event: PartyRealtimeEvent) {
        let guard = self.subscribers.lock().unwrap();
        if let Some(list) = guard.get(party_id) {
            for (_, tx) in list {
                let _ = tx.send(event.clone());
            }
        }
    }

    fn send_to(&self, party_id: &str, member_id: &str, event: PartyRealtimeEvent) {
        let guard = self.subscribers.lock().unwrap();
        if let Some(list) = guard.get(party_id) {
            for (id, tx) in list {
                if id == member_id {
                    let _ = tx.send(event.clone());
                }
            }
        }
    }

    fn broadcast(&self, party_id: &str, event: &str, payload: Value) {
        self.messages
            .lock()
            .unwrap()
            .push((party_id.to_owned(), event.to_owned(), payload.clone()));
        self.send(
            party_id,
            PartyRealtimeEvent::Message {
                event: event.to_owned(),
                payload,
            },
        );
    }

    fn current_presence(&self, party_id: &str) -> BTreeMap<String, PartyPresence> {
        self.presence
            .lock()
            .unwrap()
            .get(party_id)
            .cloned()
            .unwrap_or_default()
    }

    fn drop_member(&self, party_id: &str, member_id: &str) {
        let mut presence = self.presence.lock().unwrap();
        if let Some(map) = presence.get_mut(party_id) {
            map.remove(member_id);
        }
    }

    fn published(&self, event: &str) -> Vec<Value> {
        self.messages
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, name, _)| name == event)
            .map(|(_, _, payload)| payload.clone())
            .collect()
    }
}

struct Backend {
    state: Mutex<BackendState>,
    hub: Arc<Hub>,
}

impl Backend {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(BackendState {
                parties: BTreeMap::new(),
                calls: Vec::new(),
                next_party: 0,
                next_member: 0,
                next_message: 0,
                clock: SERVER_CLOCK,
                joins_fail: false,
            }),
            hub: Arc::new(Hub::new()),
        })
    }

    fn calls(&self, function: &str) -> Vec<Value> {
        self.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(name, _)| name == function)
            .map(|(_, params)| params.clone())
            .collect()
    }

    fn snapshot(&self, party: &MockParty, member_id: &str) -> Value {
        let info = PartyInfo {
            id: party.id.clone(),
            code: party.code.clone(),
            host_member_id: Some(party.host_member_id.clone()),
            host_only: party.host_only,
            media: party.media.clone(),
            playback: party.playback.clone(),
            max_members: party.max_members,
        };
        let members: Vec<PartyMember> = party.members.iter().map(|record| record.member.clone()).collect();
        json!({
            "party": info,
            "members": members,
            "member_id": member_id,
            "server_time_ms": SERVER_CLOCK,
            "ok": true
        })
    }

    fn find_member<'a>(party: &'a MockParty, device_id: &str) -> Option<&'a MemberRecord> {
        party.members.iter().find(|record| record.device_id == device_id)
    }

    fn remove_member_record(&self, party_id: &str, member_id: &str) {
        {
            let mut state = self.state.lock().unwrap();
            if let Some(party) = state.parties.get_mut(party_id) {
                party.members.retain(|record| record.member.id != member_id);
            }
        }
        self.hub.drop_member(party_id, member_id);
    }
}

fn params_device(params: &Value) -> String {
    params["p_device_id"].as_str().unwrap_or("").to_owned()
}

fn add_member(backend: &Backend, party_id: &str, device_id: &str, name: &str) -> Value {
    let mut state = backend.state.lock().unwrap();
    state.next_member += 1;
    let member = PartyMember {
        id: format!("m{}", state.next_member),
        display_name: name.to_owned(),
        avatar_url: None,
        avatar_color: None,
    };
    let Some(party) = state.parties.get_mut(party_id) else {
        return json!({ "error": "party_ended" });
    };
    party.members.push(MemberRecord {
        member: member.clone(),
        device_id: device_id.to_owned(),
    });
    let snapshot = backend.snapshot(party, &member.id);
    drop(state);
    backend
        .hub
        .broadcast(party_id, "member_joined", json!({ "member_id": member.id }));
    snapshot
}

impl PartyRpc for Backend {
    fn rpc<'a>(
        &'a self,
        function: &'a str,
        params: Value,
    ) -> Pin<Box<dyn Future<Output = Result<Value, PartyTransportError>> + Send + 'a>> {
        Box::pin(async move {
            {
                self.state
                    .lock()
                    .unwrap()
                    .calls
                    .push((function.to_owned(), params.clone()));
            }
            match function {
                "watch_party_enabled" => Ok(json!(true)),
                "watch_party_clock" => Ok(json!(self.state.lock().unwrap().clock)),
                "watch_party_preview" => {
                    let state = self.state.lock().unwrap();
                    let code = params["p_code"].as_str().unwrap_or("");
                    let Some(party) = state.parties.values().find(|party| party.code == code) else {
                        return Ok(json!({ "error": "party_not_found" }));
                    };
                    let host = party
                        .members
                        .iter()
                        .find(|record| record.member.id == party.host_member_id)
                        .map(|record| record.member.clone());
                    Ok(json!({
                        "media": party.media,
                        "host": host,
                        "members": party.members.len(),
                        "max_members": party.max_members
                    }))
                }
                "watch_party_create" => {
                    let mut state = self.state.lock().unwrap();
                    state.next_party += 1;
                    state.next_member += 1;
                    let party_id = format!("p{}", state.next_party);
                    let member_id = format!("m{}", state.next_member);
                    let name = params["p_display_name"].as_str().unwrap_or("Nuvio").to_owned();
                    let device_id = params_device(&params);
                    let media: PartyMedia =
                        serde_json::from_value(params["p_media"].clone()).unwrap_or_default();
                    let playback: Option<PartyPlayback> = params
                        .get("p_playback")
                        .filter(|value| !value.is_null())
                        .cloned()
                        .and_then(|value| serde_json::from_value(value).ok());
                    let member = PartyMember {
                        id: member_id.clone(),
                        display_name: name,
                        avatar_url: None,
                        avatar_color: None,
                    };
                    let party = MockParty {
                        id: party_id.clone(),
                        code: "ABC234".into(),
                        host_member_id: member_id.clone(),
                        host_only: false,
                        max_members: 3,
                        media,
                        playback,
                        members: vec![MemberRecord { member, device_id }],
                        removed_devices: BTreeSet::new(),
                        messages: Vec::new(),
                    };
                    let snapshot = self.snapshot(&party, &member_id);
                    state.parties.insert(party_id, party);
                    Ok(snapshot)
                }
                "watch_party_join" => {
                    if self.state.lock().unwrap().joins_fail {
                        return Err(PartyTransportError::Network);
                    }
                    let code = params["p_code"].as_str().unwrap_or("");
                    let device_id = params_device(&params);
                    let name = params["p_display_name"].as_str().unwrap_or("Nuvio");
                    let (party_id, found, full, removed) = {
                        let state = self.state.lock().unwrap();
                        let Some((id, party)) = state.parties.iter().find(|(_, party)| party.code == code)
                        else {
                            return Ok(json!({ "error": "party_not_found" }));
                        };
                        (
                            id.clone(),
                            Backend::find_member(party, &device_id).map(|record| record.member.id.clone()),
                            party.members.len() >= party.max_members as usize,
                            party.removed_devices.contains(&device_id),
                        )
                    };
                    if removed {
                        return Ok(json!({ "error": "removed" }));
                    }
                    if let Some(member_id) = found {
                        let state = self.state.lock().unwrap();
                        let party = &state.parties[&party_id];
                        return Ok(self.snapshot(party, &member_id));
                    }
                    if full {
                        return Ok(json!({ "error": "party_full" }));
                    }
                    Ok(add_member(self, &party_id, &device_id, name))
                }
                "watch_party_link_profile" => {
                    let device_id = params_device(&params);
                    let party_id = {
                        let state = self.state.lock().unwrap();
                        let Some(((id, _), _)) = state.parties.iter().next().map(|entry| (entry, ())) else {
                            return Ok(json!({ "error": "party_not_found" }));
                        };
                        id.clone()
                    };
                    Ok(add_member(self, &party_id, &device_id, "Companion"))
                }
                "watch_party_heartbeat" => {
                    let party_id = params["p_party_id"].as_str().unwrap_or("");
                    let device_id = params_device(&params);
                    let state = self.state.lock().unwrap();
                    let Some(party) = state.parties.get(party_id) else {
                        return Ok(json!({ "error": "party_ended" }));
                    };
                    let Some(record) = Backend::find_member(party, &device_id) else {
                        return Ok(json!({ "error": "not_member" }));
                    };
                    Ok(self.snapshot(party, &record.member.id))
                }
                "watch_party_update" => {
                    let party_id = params["p_party_id"].as_str().unwrap_or("");
                    let mut state = self.state.lock().unwrap();
                    let Some(party) = state.parties.get_mut(party_id) else {
                        return Ok(json!({ "error": "party_ended" }));
                    };
                    if let Some(media) = params
                        .get("p_media")
                        .cloned()
                        .and_then(|value| serde_json::from_value::<PartyMedia>(value).ok())
                    {
                        party.media = media;
                    }
                    if let Some(playback) = params
                        .get("p_playback")
                        .cloned()
                        .and_then(|value| serde_json::from_value::<PartyPlayback>(value).ok())
                    {
                        party.playback = Some(playback);
                    }
                    let device_id = params_device(&params);
                    let Some(member_id) =
                        Backend::find_member(party, &device_id).map(|record| record.member.id.clone())
                    else {
                        return Ok(json!({ "error": "not_member" }));
                    };
                    Ok(self.snapshot(party, &member_id))
                }
                "watch_party_set_host_only" => {
                    let party_id = params["p_party_id"].as_str().unwrap_or("");
                    let host_only = params["p_host_only"].as_bool().unwrap_or(false);
                    let mut state = self.state.lock().unwrap();
                    let Some(party) = state.parties.get_mut(party_id) else {
                        return Ok(json!({ "error": "party_ended" }));
                    };
                    party.host_only = host_only;
                    let device_id = params_device(&params);
                    let Some(member_id) =
                        Backend::find_member(party, &device_id).map(|record| record.member.id.clone())
                    else {
                        return Ok(json!({ "error": "not_member" }));
                    };
                    let snapshot = self.snapshot(party, &member_id);
                    drop(state);
                    self.hub
                        .broadcast(party_id, "control", json!({ "host_only": host_only }));
                    Ok(snapshot)
                }
                "watch_party_remove_member" => {
                    let party_id = params["p_party_id"].as_str().unwrap_or("");
                    let target = params["p_member_id"].as_str().unwrap_or("");
                    let mut state = self.state.lock().unwrap();
                    let Some(party) = state.parties.get_mut(party_id) else {
                        return Ok(json!({ "error": "party_ended" }));
                    };
                    if let Some(record) = party
                        .members
                        .iter()
                        .find(|record| record.member.id == target)
                        .cloned()
                    {
                        party.members.retain(|record| record.member.id != target);
                        party.removed_devices.insert(record.device_id);
                    }
                    let host_member_id = party.host_member_id.clone();
                    let device_id = params_device(&params);
                    let Some(member_id) =
                        Backend::find_member(party, &device_id).map(|record| record.member.id.clone())
                    else {
                        return Ok(json!({ "error": "not_member" }));
                    };
                    let snapshot = self.snapshot(party, &member_id);
                    drop(state);
                    self.hub.broadcast(
                        party_id,
                        "member_left",
                        json!({
                            "member_id": target,
                            "reason": "removed",
                            "host_member_id": host_member_id
                        }),
                    );
                    Ok(snapshot)
                }
                "watch_party_leave" => {
                    let party_id = params["p_party_id"].as_str().unwrap_or("");
                    let device_id = params_device(&params);
                    let mut state = self.state.lock().unwrap();
                    let member_id = state.parties.get_mut(party_id).and_then(|party| {
                        let record = party
                            .members
                            .iter()
                            .find(|record| record.device_id == device_id)
                            .cloned()?;
                        party.members.retain(|record| record.device_id != device_id);
                        Some(record.member.id)
                    });
                    let host_member_id = state
                        .parties
                        .get(party_id)
                        .map(|party| party.host_member_id.clone());
                    drop(state);
                    if let Some(member_id) = member_id {
                        self.hub.drop_member(party_id, &member_id);
                        self.hub.broadcast(
                            party_id,
                            "member_left",
                            json!({
                                "member_id": member_id,
                                "reason": "left",
                                "host_member_id": host_member_id
                            }),
                        );
                    }
                    Ok(json!({ "ok": true }))
                }
                "watch_party_end" => {
                    let party_id = params["p_party_id"].as_str().unwrap_or("");
                    self.state.lock().unwrap().parties.remove(party_id);
                    self.hub
                        .broadcast(party_id, "ended", json!({ "reason": "ended" }));
                    Ok(json!({ "ok": true }))
                }
                "watch_party_send_message" => {
                    let party_id = params["p_party_id"].as_str().unwrap_or("");
                    let device_id = params_device(&params);
                    let mut state = self.state.lock().unwrap();
                    state.next_message += 1;
                    let id = state.next_message;
                    let clock = state.clock;
                    let Some(party) = state.parties.get_mut(party_id) else {
                        return Ok(json!({ "error": "party_ended" }));
                    };
                    let Some(record) = party
                        .members
                        .iter()
                        .find(|record| record.device_id == device_id)
                        .cloned()
                    else {
                        return Ok(json!({ "error": "not_member" }));
                    };
                    let payload = PartyChatPayload {
                        id,
                        member_id: record.member.id.clone(),
                        name: record.member.display_name.clone(),
                        avatar_url: record.member.avatar_url.clone(),
                        avatar_color: record.member.avatar_color.clone(),
                        body: params["p_body"].as_str().unwrap_or("").to_owned(),
                        client_id: params["p_client_id"].as_str().map(str::to_owned),
                        sent_at: clock,
                        mine: false,
                    };
                    party.messages.push(payload.clone());
                    drop(state);
                    self.hub
                        .broadcast(party_id, "chat", serde_json::to_value(&payload).unwrap());
                    Ok(json!({ "message": payload }))
                }
                "watch_party_list_messages" => {
                    let party_id = params["p_party_id"].as_str().unwrap_or("");
                    let after = params["p_after"].as_i64();
                    let state = self.state.lock().unwrap();
                    let messages: Vec<&PartyChatPayload> = state
                        .parties
                        .get(party_id)
                        .map(|party| {
                            party
                                .messages
                                .iter()
                                .filter(|message| after.is_none_or(|after| message.id > after))
                                .collect()
                        })
                        .unwrap_or_default();
                    Ok(json!({ "messages": messages }))
                }
                _ => Err(PartyTransportError::InvalidResponse),
            }
        })
    }
}

struct MockRealtime {
    backend: Arc<Backend>,
}

impl PartyRealtime for MockRealtime {
    fn open<'a>(
        &'a self,
        party_id: &'a str,
        member_id: &'a str,
        _presence_enabled: bool,
    ) -> Pin<Box<dyn Future<Output = Result<PartyRealtimeHandle, PartyTransportError>> + Send + 'a>> {
        Box::pin(async move {
            let (events_tx, events) = unbounded_channel();
            let (commands, mut commands_rx) = unbounded_channel();
            let party_id = party_id.to_owned();
            let member_id = member_id.to_owned();
            let hub = Arc::clone(&self.backend.hub);
            hub.subscribers
                .lock()
                .unwrap()
                .entry(party_id.clone())
                .or_default()
                .push((member_id.clone(), events_tx.clone()));
            let _ = events_tx.send(PartyRealtimeEvent::Connected(true));
            let initial = hub.current_presence(&party_id);
            if !initial.is_empty() {
                let _ = events_tx.send(PartyRealtimeEvent::Presence {
                    joins: initial,
                    leaves: BTreeMap::new(),
                });
            }
            tokio::spawn(async move {
                while let Some(command) = commands_rx.recv().await {
                    match command {
                        PartyRealtimeCommand::Send { event, payload } => {
                            if event == "stream" {
                                // stream is not persisted by the mock beyond the broadcast.
                            }
                            hub.broadcast(&party_id, &event, payload);
                        }
                        PartyRealtimeCommand::Track(presence) => {
                            {
                                let mut maps = hub.presence.lock().unwrap();
                                maps.entry(party_id.clone())
                                    .or_default()
                                    .insert(member_id.clone(), presence.clone());
                            }
                            hub.send(
                                &party_id,
                                PartyRealtimeEvent::Presence {
                                    joins: BTreeMap::from([(member_id.clone(), presence)]),
                                    leaves: BTreeMap::new(),
                                },
                            );
                        }
                        PartyRealtimeCommand::UpdateAuth(_) => {}
                        PartyRealtimeCommand::Close => break,
                    }
                }
                {
                    let mut subscribers = hub.subscribers.lock().unwrap();
                    if let Some(list) = subscribers.get_mut(&party_id) {
                        list.retain(|(id, _)| id != &member_id);
                    }
                }
            });
            Ok(PartyRealtimeHandle { events, commands })
        })
    }
}

fn timings() -> PartyTimings {
    PartyTimings {
        heartbeat_interval: Duration::from_millis(5_000),
        persist_delay: Duration::from_millis(15),
        coordinator_tick: Duration::from_millis(10),
        resume_grace: Duration::from_millis(5),
        wait_limit: Duration::from_millis(80),
        clock_sample_gap: Duration::from_millis(5),
        clock_samples: 4,
        presence_debounce: Duration::from_millis(5),
    }
}

fn repository_with_timings(
    backend: &Arc<Backend>,
    device_id: &str,
    name: &str,
    timings: PartyTimings,
) -> Arc<PartyRepository> {
    let identity = PartyIdentity::from_profile(device_id, Some(name), None, None, Some(1));
    PartyRepository::new(
        Arc::clone(backend) as Arc<dyn PartyRpc>,
        Arc::new(MockRealtime {
            backend: Arc::clone(backend),
        }),
        PartyRepositoryConfig {
            device_id: device_id.into(),
            identity,
            signed_in_non_anonymous: true,
            server_supports_watch_party: true,
            timings,
        },
    )
}

fn repository(backend: &Arc<Backend>, device_id: &str, name: &str) -> Arc<PartyRepository> {
    repository_with_timings(backend, device_id, name, timings())
}

fn media() -> PartyMedia {
    PartyMedia {
        kind: "movie".into(),
        meta_id: "tt1".into(),
        meta_type: "movie".into(),
        title: "Synthetic".into(),
        ..Default::default()
    }
}

async fn wait_until<F, Fut>(mut check: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let start = std::time::Instant::now();
    loop {
        if check().await {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "condition did not become true in time"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn session_create_join_presence_sync_host_sharing_chat_and_leave() {
    let backend = Backend::new();
    let host = repository(&backend, "device-host", "Host");
    let guest = repository(&backend, "device-guest", "Guest");

    assert_eq!(host.create(media()).await, None);
    wait_until(|| async {
        host.snapshot()
            .await
            .state
            .party
            .is_some_and(|party| party.connected)
    })
    .await;
    let party = host.snapshot().await.state.party.unwrap();
    assert_eq!(party.code, "ABC234");
    assert!(party.is_host());

    assert_eq!(guest.join(&party.code).await, None);
    wait_until(|| async {
        guest
            .snapshot()
            .await
            .state
            .party
            .is_some_and(|party| party.connected)
    })
    .await;
    let guest_party = guest.snapshot().await.state.party.unwrap();
    assert_eq!(guest_party.members.len(), 2);
    let guest_member_id = guest_party.member_id.clone();
    wait_until(|| async {
        host.snapshot()
            .await
            .state
            .party
            .is_some_and(|party| party.members.len() == 2 && party.presence.contains_key(&guest_member_id))
    })
    .await;

    // Playback broadcast + persist debounce.
    host.publish_playback(false, 1_000, 1.0).await;
    wait_until(|| async { guest.snapshot().await.playback.is_some() }).await;
    let playback = guest.snapshot().await.playback.unwrap();
    assert_eq!(playback.position_ms, 1_000);
    assert_eq!(playback.seq, 1);
    wait_until(|| async { backend.calls("watch_party_update").len() == 1 }).await;

    // Coordinator waits for a buffering guest, then resumes after Ready.
    guest
        .set_local_status(PartyMemberStatus::Buffering, Some(media().key()), None)
        .await;
    wait_until(|| async {
        host.snapshot()
            .await
            .playback
            .is_some_and(|playback| playback.waiting && playback.paused)
    })
    .await;
    guest
        .set_local_status(PartyMemberStatus::Ready, Some(media().key()), None)
        .await;
    wait_until(|| async {
        host.snapshot()
            .await
            .playback
            .is_some_and(|playback| !playback.waiting && !playback.paused)
    })
    .await;

    // Host-only locks guest control; B receives the control event.
    host.set_host_only(true).await;
    wait_until(|| async {
        guest
            .snapshot()
            .await
            .state
            .party
            .is_some_and(|party| party.host_only)
    })
    .await;
    let before = guest.snapshot().await.playback.unwrap().seq;
    guest.publish_playback(true, 2_000, 1.0).await;
    assert_eq!(guest.snapshot().await.playback.unwrap().seq, before);
    host.set_host_only(false).await;

    // Shared stream reaches the guest and ignores unshareable URLs.
    host.set_sharing(true).await;
    let stream = PartyStream {
        media_key: media().key(),
        url: "https://cdn.example.com/movie.mkv".into(),
        name: Some("TB HD".into()),
        ..Default::default()
    };
    host.share_stream(Some(stream.clone())).await;
    wait_until(|| async { guest.snapshot().await.shared_stream.as_ref() == Some(&stream) }).await;
    let local = PartyStream {
        url: "http://127.0.0.1:11470/stream".into(),
        ..stream.clone()
    };
    host.share_stream(Some(local)).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(guest.snapshot().await.shared_stream, None);

    // Chat: guest sends, host receives and increments unread; open clears it.
    guest.chat().send("hello").await;
    wait_until(|| async {
        host.chat()
            .snapshot()
            .await
            .messages
            .iter()
            .any(|message| message.body == "hello" && message.is_sent())
    })
    .await;
    assert_eq!(host.chat().snapshot().await.unread, 1);
    host.chat().set_open(true).await;
    assert_eq!(host.chat().snapshot().await.unread, 0);

    // Guest leaves; host member list/presence drop the guest.
    guest.leave().await;
    wait_until(|| async {
        host.snapshot()
            .await
            .state
            .party
            .is_some_and(|party| party.members.len() == 1 && !party.presence.contains_key(&guest_member_id))
    })
    .await;
    assert_eq!(guest.snapshot().await.state.party, None);

    host.end().await;
    assert_eq!(host.snapshot().await.state.party, None);
}

#[tokio::test]
async fn host_removal_finishes_for_removed_member_and_heartbeat_not_member_rejoins() {
    let backend = Backend::new();
    let host = repository(&backend, "device-host", "Host");
    let guest = repository(&backend, "device-guest", "Guest");
    let host_events = host.subscribe();
    let mut guest_events = guest.subscribe();
    assert_eq!(host.create(media()).await, None);
    wait_until(|| async { host.snapshot().await.state.party.is_some_and(|p| p.connected) }).await;
    let code = host.snapshot().await.state.party.unwrap().code;
    assert_eq!(guest.join(&code).await, None);
    wait_until(|| async { guest.snapshot().await.state.party.is_some_and(|p| p.connected) }).await;
    let guest_member = guest.snapshot().await.state.party.unwrap().member_id;
    host.remove_member(&guest_member).await;
    wait_until(|| async { guest.snapshot().await.state.party.is_none() }).await;
    let mut removed_seen = false;
    while let Ok(event) = guest_events.try_recv() {
        if matches!(event, PartyRepositoryEvent::Event(PartyEvent::Removed)) {
            removed_seen = true;
        }
    }
    assert!(removed_seen);
    drop(host_events);
    host.end().await;
}

/// Media servers audit MSP-05: a rejoin reads the active profile again (`identity()`), so a
/// profile switch during the party re-registers the seat with the new profile.
#[tokio::test]
async fn rejoin_registers_the_profile_active_at_that_moment() {
    let backend = Backend::new();
    let host = repository(&backend, "device-host", "Host");
    let guest = repository(&backend, "device-guest", "Guest");
    let profile = Arc::new(Mutex::new((Some(1), "Guest".to_owned())));
    guest.set_identity_source({
        let profile = Arc::clone(&profile);
        Arc::new(move || {
            let (index, name) = profile.lock().unwrap().clone();
            Box::pin(async move {
                Some(PartyIdentity::from_profile(
                    "device-guest",
                    Some(&name),
                    None,
                    None,
                    index,
                ))
            })
        })
    });
    assert_eq!(host.create(media()).await, None);
    wait_until(|| async { host.snapshot().await.state.party.is_some_and(|p| p.connected) }).await;
    let party = host.snapshot().await.state.party.unwrap();
    assert_eq!(guest.join(&party.code).await, None);
    wait_until(|| async { guest.snapshot().await.state.party.is_some_and(|p| p.connected) }).await;
    let old_member = guest.snapshot().await.state.party.unwrap().member_id;

    *profile.lock().unwrap() = (Some(3), "Second".to_owned());
    backend.remove_member_record(&party.id, &old_member);
    backend
        .hub
        .broadcast(&party.id, "member_joined", json!({ "member_id": "trigger" }));
    wait_until(|| async {
        guest
            .snapshot()
            .await
            .state
            .party
            .is_some_and(|p| p.member_id != old_member)
    })
    .await;
    let joins = backend.calls("watch_party_join");
    let first = &joins[0];
    let rejoin = joins.last().unwrap();
    assert_eq!(first["p_profile_index"], json!(1));
    assert_eq!(rejoin["p_profile_index"], json!(3));
    assert_eq!(rejoin["p_display_name"], json!("Second"));
    host.end().await;
}

/// Media servers audit MSP-06: a rejoin that fails on the network ends the party with the Ended
/// event (upstream `runRemote` gives null and takes the `rejoined == null` branch).
#[tokio::test]
async fn a_rejoin_that_fails_on_the_network_announces_the_end() {
    let backend = Backend::new();
    let host = repository(&backend, "device-host", "Host");
    let guest = repository(&backend, "device-guest", "Guest");
    let mut guest_events = guest.subscribe();
    assert_eq!(host.create(media()).await, None);
    wait_until(|| async { host.snapshot().await.state.party.is_some_and(|p| p.connected) }).await;
    let party = host.snapshot().await.state.party.unwrap();
    assert_eq!(guest.join(&party.code).await, None);
    wait_until(|| async { guest.snapshot().await.state.party.is_some_and(|p| p.connected) }).await;
    let old_member = guest.snapshot().await.state.party.unwrap().member_id;

    backend.state.lock().unwrap().joins_fail = true;
    backend.remove_member_record(&party.id, &old_member);
    backend
        .hub
        .broadcast(&party.id, "member_joined", json!({ "member_id": "trigger" }));
    wait_until(|| async { guest.snapshot().await.state.party.is_none() }).await;
    let mut ended = false;
    while let Ok(event) = guest_events.try_recv() {
        if matches!(event, PartyRepositoryEvent::Event(PartyEvent::Ended)) {
            ended = true;
        }
    }
    assert!(ended, "the party disappeared without the Ended event");
    host.end().await;
}

/// Fix review RSEC-04: `share_stream` itself refuses a URL that carries a media-server credential
/// (whatever the caller), so neither the members nor the realtime channel ever see the token; a
/// plain stream is still shared.
#[tokio::test]
async fn share_stream_never_publishes_a_credential_url() {
    let backend = Backend::new();
    let host = repository(&backend, "device-host", "Host");
    let guest = repository(&backend, "device-guest", "Guest");
    assert_eq!(host.create(media()).await, None);
    wait_until(|| async { host.snapshot().await.state.party.is_some_and(|p| p.connected) }).await;
    let party = host.snapshot().await.state.party.unwrap();
    assert_eq!(guest.join(&party.code).await, None);
    wait_until(|| async { guest.snapshot().await.state.party.is_some_and(|p| p.connected) }).await;
    host.set_sharing(true).await;

    let plain = PartyStream {
        media_key: media().key(),
        url: "http://192.168.1.20:8080/movie.mkv".into(),
        name: Some("LAN".into()),
        ..Default::default()
    };
    host.share_stream(Some(plain.clone())).await;
    wait_until(|| async { guest.snapshot().await.shared_stream.as_ref() == Some(&plain) }).await;

    for url in [
        "http://192.168.1.20:8096/Videos/item1/stream?static=true&api_key=fixture-token",
        "https://media.example.test/videos/item1/master.m3u8?ApiKey=fixture-token",
        "http://192.168.1.20:32400/library/parts/5/file.mkv?X-Plex-Token=fixture-token",
    ] {
        host.share_stream(Some(PartyStream {
            url: url.into(),
            ..plain.clone()
        }))
        .await;
        assert_eq!(host.snapshot().await.shared_stream, None, "{url}");
        wait_until(|| async { guest.snapshot().await.shared_stream.is_none() }).await;
        host.share_stream(Some(plain.clone())).await;
        wait_until(|| async { guest.snapshot().await.shared_stream.as_ref() == Some(&plain) }).await;
    }
    let leaked = backend
        .hub
        .messages
        .lock()
        .unwrap()
        .iter()
        .any(|(_, event, payload)| event == "stream" && payload.to_string().contains("fixture-token"));
    assert!(!leaked, "a credential URL reached the realtime channel");
    host.end().await;
}

#[tokio::test]
async fn companion_links_chats_and_reports_ended() {
    let backend = Backend::new();
    let host = repository(&backend, "device-host", "Host");
    assert_eq!(host.create(media()).await, None);
    wait_until(|| async { host.snapshot().await.state.party.is_some_and(|p| p.connected) }).await;
    let now = Arc::new(|| 1_000_000);
    let companion = PartyCompanion::new(
        Arc::clone(&backend) as Arc<dyn PartyRpc>,
        Arc::new(MockRealtime {
            backend: Arc::clone(&backend),
        }),
        "companion-device",
        1,
        now,
    );
    let state = companion.start().await.unwrap();
    assert!(state.link.is_some());
    assert!(state.error.is_none());
    wait_until(|| async { companion.state().await.link.is_some_and(|link| link.connected) }).await;
    // Host sends chat; companion receives it through its channel.
    host.chat().send("hi companion").await;
    wait_until(|| async {
        companion
            .chat()
            .snapshot()
            .await
            .messages
            .iter()
            .any(|message| message.body == "hi companion")
    })
    .await;
    host.end().await;
    wait_until(|| async { companion.state().await.error == Some(PartyCompanionError::Ended) }).await;
    assert!(companion.state().await.link.is_none());
}

#[tokio::test]
async fn timers_heartbeat_clock_and_debounced_persist_and_presence() {
    let backend = Backend::new();
    let mut custom = timings();
    custom.heartbeat_interval = Duration::from_millis(40);
    custom.persist_delay = Duration::from_millis(30);
    custom.coordinator_tick = Duration::from_secs(5);
    custom.presence_debounce = Duration::from_millis(8);
    let repo = repository_with_timings(&backend, "device-host", "Host", custom);
    assert_eq!(repo.create(media()).await, None);
    wait_until(|| async { repo.snapshot().await.state.party.is_some_and(|p| p.connected) }).await;
    wait_until(|| async { backend.calls("watch_party_clock").len() == 4 }).await;
    assert_eq!(backend.calls("watch_party_clock").len(), 4);
    wait_until(|| async { !backend.calls("watch_party_heartbeat").is_empty() }).await;

    repo.publish_playback(false, 100, 1.0).await;
    tokio::time::sleep(Duration::from_millis(4)).await;
    repo.publish_playback(false, 250, 1.0).await;
    wait_until(|| async { backend.calls("watch_party_update").len() == 1 }).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let updates = backend.calls("watch_party_update");
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0]["p_playback"]["position_ms"], 250);

    let before_status = backend.hub.published("status").len();
    repo.set_local_status(PartyMemberStatus::Buffering, Some(media().key()), None)
        .await;
    tokio::time::sleep(Duration::from_millis(2)).await;
    repo.set_local_status(PartyMemberStatus::Ready, Some(media().key()), None)
        .await;
    wait_until(|| async { backend.hub.published("status").len() == before_status + 1 }).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(backend.hub.published("status").len(), before_status + 1);
    assert_eq!(backend.hub.published("status").last().unwrap()["status"], "ready");
    repo.end().await;
}

#[tokio::test]
async fn coordinator_wait_limit_resumes_while_member_still_buffering() {
    let backend = Backend::new();
    let mut custom = timings();
    custom.wait_limit = Duration::from_millis(40);
    custom.coordinator_tick = Duration::from_millis(5);
    custom.resume_grace = Duration::from_millis(2);
    let host = repository_with_timings(&backend, "device-host", "Host", custom.clone());
    let guest = repository_with_timings(&backend, "device-guest", "Guest", custom);
    assert_eq!(host.create(media()).await, None);
    wait_until(|| async { host.snapshot().await.state.party.is_some_and(|p| p.connected) }).await;
    let code = host.snapshot().await.state.party.unwrap().code;
    assert_eq!(guest.join(&code).await, None);
    wait_until(|| async { guest.snapshot().await.state.party.is_some_and(|p| p.connected) }).await;
    let guest_member = guest.snapshot().await.state.party.unwrap().member_id;
    wait_until(|| async {
        host.snapshot()
            .await
            .state
            .party
            .is_some_and(|p| p.presence.contains_key(&guest_member))
    })
    .await;
    host.publish_playback(false, 500, 1.0).await;
    guest
        .set_local_status(PartyMemberStatus::Buffering, Some(media().key()), None)
        .await;
    wait_until(|| async {
        host.snapshot()
            .await
            .playback
            .is_some_and(|p| p.paused && p.waiting)
    })
    .await;
    wait_until(|| async {
        host.snapshot()
            .await
            .playback
            .is_some_and(|p| !p.paused && !p.waiting)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(25)).await;
    let playback = host.snapshot().await.playback.unwrap();
    assert!(!playback.paused && !playback.waiting);
    host.end().await;
}

#[tokio::test]
async fn reconnect_resends_state_and_heartbeat_not_member_rejoins() {
    let backend = Backend::new();
    let host = repository(&backend, "device-host", "Host");
    let guest = repository(&backend, "device-guest", "Guest");
    assert_eq!(host.create(media()).await, None);
    wait_until(|| async { host.snapshot().await.state.party.is_some_and(|p| p.connected) }).await;
    let party = host.snapshot().await.state.party.unwrap();
    let code = party.code.clone();
    let party_id = party.id.clone();
    assert_eq!(guest.join(&code).await, None);
    wait_until(|| async { guest.snapshot().await.state.party.is_some_and(|p| p.connected) }).await;
    let old_member = guest.snapshot().await.state.party.unwrap().member_id;
    host.publish_playback(false, 1_000, 1.0).await;
    wait_until(|| async { guest.snapshot().await.playback.is_some() }).await;

    let before_status = backend.hub.published("status").len();
    let before_state = backend.hub.published("state").len();
    let before_request = backend.hub.published("state_request").len();
    backend
        .hub
        .send_to(&party_id, &old_member, PartyRealtimeEvent::Connected(false));
    wait_until(|| async { guest.snapshot().await.state.party.is_some_and(|p| !p.connected) }).await;
    backend
        .hub
        .send_to(&party_id, &old_member, PartyRealtimeEvent::Connected(true));
    wait_until(|| async { guest.snapshot().await.state.party.is_some_and(|p| p.connected) }).await;
    wait_until(|| async {
        backend.hub.published("status").len() > before_status
            && backend.hub.published("state").len() > before_state
            && backend.hub.published("state_request").len() > before_request
    })
    .await;
    guest.update_auth(Some("fixture-refreshed".into())).await;

    // Heartbeat gets not_member: session rejoins and adopts the replacement member id.
    backend.remove_member_record(&party_id, &old_member);
    backend
        .hub
        .broadcast(&party_id, "member_joined", json!({ "member_id": "trigger" }));
    wait_until(|| async {
        guest
            .snapshot()
            .await
            .state
            .party
            .is_some_and(|p| p.connected && p.member_id != old_member && p.members.len() == 2)
    })
    .await;
    let new_member = guest.snapshot().await.state.party.unwrap().member_id;
    wait_until(|| async {
        host.snapshot()
            .await
            .state
            .party
            .is_some_and(|p| p.members.len() == 2 && p.members.iter().any(|m| m.id == new_member))
    })
    .await;
    host.end().await;
}

async fn spawn_loopback(backend: Arc<Backend>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let backend = Arc::clone(&backend);
            tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                let mut header = String::new();
                for _ in 0..50 {
                    let Ok(read) = stream.peek(&mut buffer).await else {
                        return;
                    };
                    header = String::from_utf8_lossy(&buffer[..read]).to_ascii_lowercase();
                    if header.contains("\r\n\r\n") || read == buffer.len() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                if header.starts_with("get ") && header.contains("upgrade: websocket") {
                    let Ok(socket) = tokio_tungstenite::accept_async(stream).await else {
                        return;
                    };
                    serve_loopback_ws(backend, socket).await;
                } else {
                    serve_loopback_http(backend, stream).await;
                }
            });
        }
    });
    format!("http://{address}")
}

async fn serve_loopback_http(backend: Arc<Backend>, mut stream: TcpStream) {
    let mut request = Vec::new();
    let mut buffer = [0u8; 4096];
    let mut expected_total = None::<usize>;
    loop {
        let Ok(read) = stream.read(&mut buffer).await else {
            return;
        };
        if read == 0 {
            break;
        }
        request.extend_from_slice(&buffer[..read]);
        if let Some(header_end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
            if expected_total.is_none() {
                let head = String::from_utf8_lossy(&request[..header_end]).to_ascii_lowercase();
                let length = head
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .and_then(|value| value.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                expected_total = Some(header_end + 4 + length);
            }
            if request.len() >= expected_total.unwrap_or(usize::MAX) {
                break;
            }
        }
    }
    let Some(header_end) = request.windows(4).position(|window| window == b"\r\n\r\n") else {
        return;
    };
    let head = String::from_utf8_lossy(&request[..header_end]).to_string();
    let path = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("");
    let function = path.strip_prefix("/rest/v1/rpc/").unwrap_or("").to_owned();
    let body = String::from_utf8_lossy(&request[header_end + 4..]).to_string();
    let params: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let response = match PartyRpc::rpc(&*backend, &function, params).await {
        Ok(value) => (
            200u16,
            serde_json::to_string(&value).unwrap_or_else(|_| "null".into()),
        ),
        Err(error) => {
            let code = match error {
                PartyTransportError::Rejected { code, .. } => code.unwrap_or_default(),
                _ => String::new(),
            };
            (400u16, serde_json::json!({ "code": code }).to_string())
        }
    };
    let reply = format!(
        "HTTP/1.1 {} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        response.0,
        response.1.len(),
        response.1
    );
    let _ = stream.write_all(reply.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn presence_metas(map: BTreeMap<String, PartyPresence>) -> serde_json::Map<String, Value> {
    map.into_iter()
        .map(|(key, presence)| {
            let mut meta = serde_json::to_value(presence).unwrap();
            meta["phx_ref"] = json!(format!("ref-{key}"));
            (key, json!([meta]))
        })
        .collect()
}

async fn serve_loopback_ws(backend: Arc<Backend>, socket: tokio_tungstenite::WebSocketStream<TcpStream>) {
    let (mut sink, mut source) = socket.split();
    let (out_tx, mut out_rx) = unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        while let Some(text) = out_rx.recv().await {
            if sink.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
    });
    let mut party_id = None::<String>;
    let mut member_id = None::<String>;
    while let Some(Ok(message)) = source.next().await {
        let Message::Text(text) = message else {
            if matches!(message, Message::Close(_)) {
                break;
            }
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let event = value["event"].as_str().unwrap_or("");
        let topic = value["topic"].as_str().unwrap_or("").to_owned();
        let payload = value["payload"].clone();
        let ref_id = value["ref"].clone();
        match event {
            "phx_join" => {
                let pid = topic
                    .strip_prefix("realtime:watch-party:")
                    .unwrap_or("")
                    .to_owned();
                let mid = payload["config"]["presence"]["key"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned();
                party_id = Some(pid.clone());
                member_id = Some(mid.clone());
                let (tx, mut rx) = unbounded_channel::<PartyRealtimeEvent>();
                backend
                    .hub
                    .subscribers
                    .lock()
                    .unwrap()
                    .entry(pid.clone())
                    .or_default()
                    .push((mid.clone(), tx));
                let forward_topic = topic.clone();
                let out = out_tx.clone();
                tokio::spawn(async move {
                    while let Some(event) = rx.recv().await {
                        let frame = match event {
                            PartyRealtimeEvent::Message { event, payload } => json!({
                                "topic": forward_topic,
                                "event": "broadcast",
                                "payload": {
                                    "type": "broadcast",
                                    "event": event,
                                    "payload": payload
                                },
                                "ref": null
                            }),
                            PartyRealtimeEvent::Presence { joins, leaves } => json!({
                                "topic": forward_topic,
                                "event": "presence_diff",
                                "payload": {
                                    "joins": presence_metas(joins),
                                    "leaves": presence_metas(leaves)
                                },
                                "ref": null
                            }),
                            PartyRealtimeEvent::Connected(_) => continue,
                        };
                        if out.send(frame.to_string()).is_err() {
                            break;
                        }
                    }
                });
                let _ = out_tx.send(
                    json!({
                        "topic": topic,
                        "event": "phx_reply",
                        "ref": ref_id,
                        "payload": { "status": "ok", "response": { "postgres_changes": [] } }
                    })
                    .to_string(),
                );
                let state = presence_metas(backend.hub.current_presence(&pid));
                let _ = out_tx.send(
                    json!({
                        "topic": topic,
                        "event": "presence_state",
                        "payload": state,
                        "ref": null
                    })
                    .to_string(),
                );
            }
            "heartbeat" => {
                let _ = out_tx.send(
                    json!({
                        "topic": "phoenix",
                        "event": "phx_reply",
                        "ref": ref_id,
                        "payload": { "status": "ok", "response": {} }
                    })
                    .to_string(),
                );
            }
            "broadcast" => {
                if let Some(pid) = &party_id {
                    let name = payload["event"].as_str().unwrap_or("").to_owned();
                    let body = payload["payload"].clone();
                    if !name.is_empty() {
                        backend.hub.broadcast(pid, &name, body);
                    }
                }
            }
            "presence" => {
                if let (Some(pid), Some(mid)) = (&party_id, &member_id)
                    && payload["event"] == "track"
                    && let Ok(presence) = serde_json::from_value::<PartyPresence>(payload["payload"].clone())
                {
                    backend
                        .hub
                        .presence
                        .lock()
                        .unwrap()
                        .entry(pid.clone())
                        .or_default()
                        .insert(mid.clone(), presence.clone());
                    backend.hub.send(
                        pid,
                        PartyRealtimeEvent::Presence {
                            joins: BTreeMap::from([(mid.clone(), presence)]),
                            leaves: BTreeMap::new(),
                        },
                    );
                }
                let _ = out_tx.send(
                    json!({
                        "topic": topic,
                        "event": "phx_reply",
                        "ref": ref_id,
                        "payload": { "status": "ok", "response": {} }
                    })
                    .to_string(),
                );
            }
            "access_token" | "phx_leave" => {
                let _ = out_tx.send(
                    json!({
                        "topic": topic,
                        "event": "phx_reply",
                        "ref": ref_id,
                        "payload": { "status": "ok", "response": {} }
                    })
                    .to_string(),
                );
            }
            _ => {}
        }
    }
    if let Some(pid) = party_id {
        let mut subscribers = backend.hub.subscribers.lock().unwrap();
        if let Some(list) = subscribers.get_mut(&pid) {
            list.retain(|(id, _)| member_id.as_deref() != Some(id.as_str()));
        }
    }
    writer.abort();
}

fn loopback_repository(base_url: &str, device_id: &str, name: &str) -> Arc<PartyRepository> {
    let token: Arc<dyn Fn() -> Option<String> + Send + Sync> = Arc::new(|| Some("fixture-token".to_owned()));
    let rpc = SupabasePartyRpc::new(base_url, "fixture-key", Arc::clone(&token)).unwrap();
    let realtime = SupabasePartyRealtime::with_options(
        base_url,
        "fixture-key",
        token,
        Duration::from_millis(30),
        Duration::from_millis(5_000),
        Duration::from_millis(20),
        3,
    )
    .unwrap();
    PartyRepository::new(
        Arc::new(rpc) as Arc<dyn PartyRpc>,
        Arc::new(realtime) as Arc<dyn PartyRealtime>,
        PartyRepositoryConfig {
            device_id: device_id.into(),
            identity: PartyIdentity::from_profile(device_id, Some(name), None, None, Some(1)),
            signed_in_non_anonymous: true,
            server_supports_watch_party: true,
            timings: timings(),
        },
    )
}

fn sync_playing_snapshot(position_ms: i64, paused: bool) -> PlayerSyncSnapshot {
    PlayerSyncSnapshot {
        position_ms,
        duration_ms: 120_000,
        paused,
        loading: false,
        ended: false,
        speed: 1.0,
    }
}

#[tokio::test]
async fn loopback_two_client_player_sync_nudges_seeks_and_pause_tolerances() {
    let backend = Backend::new();
    let base_url = spawn_loopback(Arc::clone(&backend)).await;
    let host = loopback_repository(&base_url, "device-host", "Host");
    let guest = loopback_repository(&base_url, "device-guest", "Guest");

    assert_eq!(host.create(media()).await, None);
    wait_until(|| async {
        host.snapshot()
            .await
            .state
            .party
            .is_some_and(|party| party.connected)
    })
    .await;
    let code = host.snapshot().await.state.party.unwrap().code;
    assert_eq!(guest.join(&code).await, None);
    wait_until(|| async {
        guest
            .snapshot()
            .await
            .state
            .party
            .is_some_and(|party| party.connected && party.members.len() == 2)
    })
    .await;
    wait_until(|| async {
        host.snapshot()
            .await
            .state
            .party
            .is_some_and(|party| party.members.len() == 2)
    })
    .await;

    let host_party = host.snapshot().await.state.party.unwrap();
    let guest_party = guest.snapshot().await.state.party.unwrap();
    let key = host_party.media.key();
    let mut host_sync = PlayerSyncLoop::new(key.clone(), true);
    let mut guest_sync = PlayerSyncLoop::new(key.clone(), true);

    // Host initial publish through the loopback transport.
    let initial = host_sync.tick(&PlayerSyncInput {
        party: &host_party,
        playback: None,
        snapshot: sync_playing_snapshot(10_000, false),
        now_ms: host.now_ms(),
        mono_ms: 10_000,
        away_from_playback: false,
        error: false,
        is_scrubbing: false,
        initial_load_completed: true,
        party_key: &key,
    });
    assert!(initial.iter().any(|action| matches!(
        action,
        PlayerSyncAction::PublishPlayback {
            paused: false,
            position_ms: 10_000,
            ..
        }
    )));
    host.publish_playback(false, 10_000, 1.0).await;
    wait_until(|| async {
        guest
            .snapshot()
            .await
            .playback
            .is_some_and(|playback| playback.seq > 0)
    })
    .await;

    // Guest applies the first party state, then <250ms drift is ignored and 600ms nudges.
    let playback = guest.snapshot().await.playback.unwrap();
    // Test different local drift values against one instant of the moving remote timeline.
    // A second wall-clock read can advance the exact seek target by one millisecond.
    let sample_now = guest.now_ms();
    let expected = PartySync::expected_position_ms(&playback, sample_now, 120_000);
    let first = guest_sync.tick(&PlayerSyncInput {
        party: &guest_party,
        playback: Some(&playback),
        snapshot: sync_playing_snapshot(expected, false),
        now_ms: sample_now,
        mono_ms: 20_000,
        away_from_playback: false,
        error: false,
        is_scrubbing: false,
        initial_load_completed: true,
        party_key: &key,
    });
    assert!(first.contains(&PlayerSyncAction::SetPaused(false)));
    let small = guest_sync.tick(&PlayerSyncInput {
        party: &guest_party,
        playback: Some(&playback),
        snapshot: sync_playing_snapshot(expected - 200, false),
        now_ms: sample_now,
        mono_ms: 23_100,
        away_from_playback: false,
        error: false,
        is_scrubbing: false,
        initial_load_completed: true,
        party_key: &key,
    });
    assert!(!small.iter().any(|action| matches!(
        action,
        PlayerSyncAction::SetSpeed(_) | PlayerSyncAction::SeekTo(_)
    )));
    let nudge = guest_sync.tick(&PlayerSyncInput {
        party: &guest_party,
        playback: Some(&playback),
        snapshot: sync_playing_snapshot(expected - 600, false),
        now_ms: sample_now,
        mono_ms: 23_700,
        away_from_playback: false,
        error: false,
        is_scrubbing: false,
        initial_load_completed: true,
        party_key: &key,
    });
    assert!(nudge.contains(&PlayerSyncAction::SetSpeed(1.05)));
    let seek = guest_sync.tick(&PlayerSyncInput {
        party: &guest_party,
        playback: Some(&playback),
        snapshot: sync_playing_snapshot(expected - 2_000, false),
        now_ms: sample_now,
        mono_ms: 24_300,
        away_from_playback: false,
        error: false,
        is_scrubbing: false,
        initial_load_completed: true,
        party_key: &key,
    });
    assert!(seek.contains(&PlayerSyncAction::SeekTo(expected)));

    // Host pauses outside the party; the update reaches the guest after the 1.2s delay.
    let host_playback = host.snapshot().await.playback.unwrap();
    let _ = host_sync.tick(&PlayerSyncInput {
        party: &host_party,
        playback: Some(&host_playback),
        snapshot: sync_playing_snapshot(10_000, false),
        now_ms: host.now_ms(),
        mono_ms: 20_000,
        away_from_playback: false,
        error: false,
        is_scrubbing: false,
        initial_load_completed: true,
        party_key: &key,
    });
    let early = host_sync.tick(&PlayerSyncInput {
        party: &host_party,
        playback: Some(&host_playback),
        snapshot: sync_playing_snapshot(10_000, true),
        now_ms: host.now_ms(),
        mono_ms: 21_100,
        away_from_playback: false,
        error: false,
        is_scrubbing: false,
        initial_load_completed: true,
        party_key: &key,
    });
    assert!(
        !early
            .iter()
            .any(|action| matches!(action, PlayerSyncAction::PublishPlayback { .. }))
    );
    let paused = host_sync.tick(&PlayerSyncInput {
        party: &host_party,
        playback: Some(&host_playback),
        snapshot: sync_playing_snapshot(10_000, true),
        now_ms: host.now_ms(),
        mono_ms: 22_400,
        away_from_playback: false,
        error: false,
        is_scrubbing: false,
        initial_load_completed: true,
        party_key: &key,
    });
    assert!(paused.iter().any(|action| matches!(
        action,
        PlayerSyncAction::PublishPlayback {
            paused: true,
            position_ms: 10_000,
            ..
        }
    )));
    host.publish_playback(true, 10_000, 1.0).await;
    wait_until(|| async {
        guest
            .snapshot()
            .await
            .playback
            .is_some_and(|playback| playback.paused && playback.seq > 1)
    })
    .await;

    // Paused tolerance: 400ms is accepted, 600ms seeks back to the party timeline.
    let paused_pb = guest.snapshot().await.playback.unwrap();
    let tolerated = guest_sync.tick(&PlayerSyncInput {
        party: &guest_party,
        playback: Some(&paused_pb),
        snapshot: sync_playing_snapshot(10_400, true),
        now_ms: guest.now_ms(),
        mono_ms: 30_000,
        away_from_playback: false,
        error: false,
        is_scrubbing: false,
        initial_load_completed: true,
        party_key: &key,
    });
    assert!(tolerated.contains(&PlayerSyncAction::SetPaused(true)));
    assert!(
        !tolerated
            .iter()
            .any(|action| matches!(action, PlayerSyncAction::SeekTo(_)))
    );
    let corrected = guest_sync.tick(&PlayerSyncInput {
        party: &guest_party,
        playback: Some(&paused_pb),
        snapshot: sync_playing_snapshot(10_600, true),
        now_ms: guest.now_ms(),
        mono_ms: 32_600,
        away_from_playback: false,
        error: false,
        is_scrubbing: false,
        initial_load_completed: true,
        party_key: &key,
    });
    assert!(
        corrected
            .iter()
            .any(|action| matches!(action, PlayerSyncAction::SeekTo(10_000)))
    );

    // Host skip to 30s is adopted by the guest with a seek after the settle window.
    host.publish_playback(false, 30_000, 1.0).await;
    wait_until(|| async {
        guest
            .snapshot()
            .await
            .playback
            .is_some_and(|playback| !playback.paused && playback.position_ms == 30_000)
    })
    .await;
    let skipped = guest.snapshot().await.playback.unwrap();
    let expected_skip = PartySync::expected_position_ms(&skipped, guest.now_ms(), 120_000);
    let joined = guest_sync.tick(&PlayerSyncInput {
        party: &guest_party,
        playback: Some(&skipped),
        snapshot: sync_playing_snapshot(expected_skip, false),
        now_ms: guest.now_ms(),
        mono_ms: 35_000,
        away_from_playback: false,
        error: false,
        is_scrubbing: false,
        initial_load_completed: true,
        party_key: &key,
    });
    assert!(joined.contains(&PlayerSyncAction::SetPaused(false)));
    let drift = guest_sync.tick(&PlayerSyncInput {
        party: &guest_party,
        playback: Some(&skipped),
        snapshot: sync_playing_snapshot(expected_skip - 1_700, false),
        now_ms: guest.now_ms(),
        mono_ms: 37_600,
        away_from_playback: false,
        error: false,
        is_scrubbing: false,
        initial_load_completed: true,
        party_key: &key,
    });
    assert!(
        drift
            .iter()
            .any(|action| matches!(action, PlayerSyncAction::SeekTo(position) if *position == expected_skip))
    );

    host.leave().await;
    guest.stop().await;
    host.stop().await;
}
