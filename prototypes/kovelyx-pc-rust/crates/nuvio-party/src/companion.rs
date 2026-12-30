//! `PartyCompanion` (`PartyCompanion.kt`): same-account secondary-device chat link.

use std::sync::Arc;

use serde_json::Value;
use tokio::sync::{Mutex, broadcast};
use tokio::task::AbortHandle;

use crate::api::{self, PartyRpc};
use crate::chat_service::PartyChatService;
use crate::models::{PartyMedia, PartyMember, PartySnapshot};
use crate::realtime::{PartyRealtime, PartyRealtimeCommand, PartyRealtimeEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartyCompanionError {
    SeatLeft,
    Ended,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartyCompanionLink {
    pub party_id: String,
    pub member_id: String,
    pub members: Vec<PartyMember>,
    pub media: PartyMedia,
    pub connected: bool,
    pub reconnecting: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartyCompanionState {
    pub link: Option<PartyCompanionLink>,
    pub error: Option<PartyCompanionError>,
}

impl PartyCompanionState {
    pub fn active(&self) -> bool {
        self.link.is_some() || self.error.is_some()
    }
}

pub struct PartyCompanion {
    rpc: Arc<dyn PartyRpc>,
    realtime: Arc<dyn PartyRealtime>,
    device_id: String,
    profile_index: i32,
    chat: Arc<PartyChatService>,
    inner: Mutex<CompanionInner>,
    events: broadcast::Sender<()>,
}

struct CompanionInner {
    state: PartyCompanionState,
    commands: Option<tokio::sync::mpsc::UnboundedSender<PartyRealtimeCommand>>,
    task: Option<AbortHandle>,
}

impl PartyCompanion {
    pub fn new(
        rpc: Arc<dyn PartyRpc>,
        realtime: Arc<dyn PartyRealtime>,
        device_id: impl Into<String>,
        profile_index: i32,
        now_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Arc<Self> {
        let device_id = device_id.into();
        let chat = Arc::new(PartyChatService::new(Arc::clone(&rpc), device_id.clone(), now_ms));
        Arc::new(Self {
            rpc,
            realtime,
            device_id,
            profile_index,
            chat,
            events: broadcast::channel(32).0,
            inner: Mutex::new(CompanionInner {
                state: PartyCompanionState::default(),
                commands: None,
                task: None,
            }),
        })
    }

    pub fn chat(&self) -> Arc<PartyChatService> {
        Arc::clone(&self.chat)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<()> {
        self.events.subscribe()
    }

    fn emit_change(&self) {
        let _ = self.events.send(());
    }

    pub async fn state(&self) -> PartyCompanionState {
        self.inner.lock().await.state.clone()
    }

    /// Forwards an auth-token change to the companion realtime channel.
    pub async fn update_auth(&self, token: Option<String>) {
        let commands = self.inner.lock().await.commands.clone();
        if let Some(commands) = commands {
            let _ = commands.send(PartyRealtimeCommand::UpdateAuth(token));
        }
    }

    /// `PartyCompanion.start/link`: links this profile to an existing party as a companion.
    pub async fn start(self: &Arc<Self>) -> Option<PartyCompanionState> {
        let snapshot = api::link_profile(self.rpc.as_ref(), &self.device_id, self.profile_index, None)
            .await
            .ok()?;
        if snapshot.error.is_some() {
            return None;
        }
        self.open(snapshot).await;
        Some(self.state().await)
    }

    pub async fn leave(&self) {
        self.end(None).await;
    }

    pub async fn stop(&self) {
        self.end(None).await;
    }

    async fn open(self: &Arc<Self>, snapshot: PartySnapshot) {
        let Some(info) = snapshot.party.clone() else {
            return;
        };
        let Some(member_id) = snapshot.member_id.clone() else {
            return;
        };
        let link = PartyCompanionLink {
            party_id: info.id.clone(),
            member_id: member_id.clone(),
            members: snapshot.members.clone(),
            media: info.media.clone(),
            connected: false,
            reconnecting: false,
        };
        {
            let mut inner = self.inner.lock().await;
            inner.state = PartyCompanionState {
                link: Some(link.clone()),
                error: None,
            };
        }
        self.chat
            .start(crate::PartyChatRoom {
                party_id: info.id.clone(),
                member_id: member_id.clone(),
                members: snapshot.members.clone(),
            })
            .await;
        self.emit_change();
        let Ok(handle) = self.realtime.open(&info.id, &member_id, false).await else {
            return;
        };
        let commands = handle.commands.clone();
        let repo = Arc::clone(self);
        let task = tokio::spawn(async move {
            let mut events = handle.events;
            while let Some(event) = events.recv().await {
                match event {
                    PartyRealtimeEvent::Message { event, payload } => {
                        repo.on_message(&event, payload).await;
                    }
                    PartyRealtimeEvent::Presence { .. } => {}
                    PartyRealtimeEvent::Connected(connected) => {
                        repo.on_connection(connected).await;
                    }
                }
            }
        });
        let mut inner = self.inner.lock().await;
        inner.commands = Some(commands);
        inner.task = Some(task.abort_handle());
        drop(inner);
        self.emit_change();
    }

    async fn on_connection(&self, connected: bool) {
        let link = {
            let mut inner = self.inner.lock().await;
            let Some(link) = inner.state.link.clone() else {
                return;
            };
            let next = PartyCompanionLink {
                connected,
                reconnecting: !connected && (link.connected || link.reconnecting),
                ..link.clone()
            };
            inner.state.link = Some(next.clone());
            next
        };
        if !connected {
            self.emit_change();
            return;
        }
        let snapshot = api::link_profile(
            self.rpc.as_ref(),
            &self.device_id,
            self.profile_index,
            Some(&link.member_id),
        )
        .await
        .ok();
        match snapshot {
            Some(snapshot) if snapshot.error.is_none() => {
                {
                    let mut inner = self.inner.lock().await;
                    if let Some(current) = inner.state.link.as_mut() {
                        current.members = snapshot.members;
                        if let Some(info) = snapshot.party {
                            current.media = info.media;
                        }
                    }
                }
                self.chat.refresh().await;
                self.emit_change();
            }
            Some(snapshot) if snapshot.error.as_deref() == Some("party_ended") => {
                self.end(Some(PartyCompanionError::Ended)).await;
            }
            _ => {
                self.end(Some(PartyCompanionError::SeatLeft)).await;
            }
        }
    }

    async fn on_message(&self, event: &str, payload: Value) {
        let link = {
            let inner = self.inner.lock().await;
            inner.state.link.clone()
        };
        let Some(link) = link else {
            return;
        };
        match event {
            "chat" => self.chat.receive(payload).await,
            "media" => {
                if let Some(media) = payload
                    .get("media")
                    .cloned()
                    .and_then(|value| serde_json::from_value::<PartyMedia>(value).ok())
                {
                    let mut inner = self.inner.lock().await;
                    if let Some(current) = inner.state.link.as_mut() {
                        current.media = media;
                    }
                    drop(inner);
                    self.emit_change();
                }
            }
            "member_left" => {
                if payload.get("member_id").and_then(Value::as_str) == Some(link.member_id.as_str()) {
                    self.end(Some(PartyCompanionError::SeatLeft)).await;
                }
            }
            "ended" => {
                self.end(Some(PartyCompanionError::Ended)).await;
            }
            _ => {}
        }
    }

    async fn end(&self, error: Option<PartyCompanionError>) {
        let had_link = {
            let mut inner = self.inner.lock().await;
            let had_link = inner.state.link.is_some();
            if let Some(commands) = inner.commands.take() {
                let _ = commands.send(PartyRealtimeCommand::Close);
            }
            if let Some(task) = inner.task.take() {
                task.abort();
            }
            inner.state = PartyCompanionState { link: None, error };
            had_link
        };
        if had_link {
            self.chat.stop().await;
        }
        self.emit_change();
    }
}
