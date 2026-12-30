//! `PartyRepository` (`PartyRepository.kt`): session state machine, realtime handlers,
//! heartbeat/persist/coordinator loops, chat and shared-stream state.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::{Mutex, broadcast};
use tokio::task::AbortHandle;
use tokio::time::sleep;

use crate::api::{self, PartyIdentity, PartyRpc};
use crate::chat_service::PartyChatService;
use crate::clock::{PartyClock, PartyTimeMark};
use crate::code::normalize_party_code;
use crate::models::{
    ActiveParty, PartyError, PartyEvent, PartyMedia, PartyMemberStatus, PartyNotice, PartyPlayback,
    PartyPresence, PartyPreview, PartySnapshot, PartyStream, PartyUiState, party_error_of,
};
use crate::realtime::{PartyRealtime, PartyRealtimeCommand, PartyRealtimeEvent};
use crate::stream::is_shareable_stream_url;
use crate::sync::PartySync;

pub const DEFAULT_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2 * 60);
pub const DEFAULT_PERSIST_DELAY: Duration = Duration::from_millis(1_500);
pub const DEFAULT_COORDINATOR_TICK: Duration = Duration::from_millis(500);
pub const DEFAULT_RESUME_GRACE: Duration = Duration::from_secs(3);
pub const DEFAULT_WAIT_LIMIT: Duration = Duration::from_secs(15);
pub const DEFAULT_CLOCK_SAMPLE_GAP: Duration = Duration::from_millis(400);
pub const DEFAULT_CLOCK_SAMPLES: usize = 4;
pub const DEFAULT_PRESENCE_DEBOUNCE: Duration = Duration::from_millis(250);

#[derive(Debug, Clone)]
pub struct PartyTimings {
    pub heartbeat_interval: Duration,
    pub persist_delay: Duration,
    pub coordinator_tick: Duration,
    pub resume_grace: Duration,
    pub wait_limit: Duration,
    pub clock_sample_gap: Duration,
    pub clock_samples: usize,
    pub presence_debounce: Duration,
}

impl Default for PartyTimings {
    fn default() -> Self {
        Self {
            heartbeat_interval: DEFAULT_HEARTBEAT_INTERVAL,
            persist_delay: DEFAULT_PERSIST_DELAY,
            coordinator_tick: DEFAULT_COORDINATOR_TICK,
            resume_grace: DEFAULT_RESUME_GRACE,
            wait_limit: DEFAULT_WAIT_LIMIT,
            clock_sample_gap: DEFAULT_CLOCK_SAMPLE_GAP,
            clock_samples: DEFAULT_CLOCK_SAMPLES,
            presence_debounce: DEFAULT_PRESENCE_DEBOUNCE,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PartyRepositoryConfig {
    pub device_id: String,
    pub identity: PartyIdentity,
    pub signed_in_non_anonymous: bool,
    pub server_supports_watch_party: bool,
    pub timings: PartyTimings,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PartyRepositoryEvent {
    State,
    Event(PartyEvent),
    Notice(PartyNotice),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PartyRepositorySnapshot {
    pub state: PartyUiState,
    pub playback: Option<PartyPlayback>,
    pub shared_stream: Option<PartyStream>,
    pub enabled: bool,
    pub supported: bool,
}

struct SessionHandles {
    commands: tokio::sync::mpsc::UnboundedSender<PartyRealtimeCommand>,
    tasks: Vec<AbortHandle>,
    persist: Option<AbortHandle>,
    presence: Option<AbortHandle>,
}

#[derive(Default)]
struct Inner {
    state: PartyUiState,
    playback: Option<PartyPlayback>,
    shared_stream: Option<PartyStream>,
    local_presence: Option<PartyPresence>,
    ignored_waiting: BTreeSet<String>,
    wait_started_at: Option<Instant>,
    resumed_at: Option<Instant>,
    rejoining: bool,
    session: Option<SessionHandles>,
}

/// `PartyRepository.identity()`: reads the active profile when a request is made. `None` keeps
/// the identity the repository was created with.
pub type PartyIdentitySource = Arc<
    dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<PartyIdentity>> + Send>>
        + Send
        + Sync,
>;

enum StartMode {
    Create(Box<PartyMedia>),
    Join(String),
}

pub struct PartyRepository {
    rpc: Arc<dyn PartyRpc>,
    realtime: Arc<dyn PartyRealtime>,
    device_id: String,
    identity: PartyIdentity,
    identity_source: StdMutex<Option<PartyIdentitySource>>,
    can_use_account: bool,
    supported: AtomicBool,
    enabled: AtomicBool,
    native_media_authority: AtomicBool,
    timings: PartyTimings,
    clock: Arc<StdMutex<PartyClock>>,
    chat: Arc<PartyChatService>,
    inner: Mutex<Inner>,
    /// `PartyRepository.mutex`: `start`, `leave`, `end` and the rejoin run one at a time, so a
    /// rejoin still waiting on the network never ends or replaces a party joined or left since
    /// (fix review RMSP-01).
    op_lock: Mutex<()>,
    events: broadcast::Sender<PartyRepositoryEvent>,
}

impl PartyRepository {
    pub fn new(
        rpc: Arc<dyn PartyRpc>,
        realtime: Arc<dyn PartyRealtime>,
        config: PartyRepositoryConfig,
    ) -> Arc<Self> {
        let clock = Arc::new(StdMutex::new(PartyClock::system()));
        let clock_for_chat = Arc::clone(&clock);
        let chat = Arc::new(PartyChatService::new(
            Arc::clone(&rpc),
            config.device_id.clone(),
            Arc::new(move || {
                clock_for_chat
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .now_ms()
            }),
        ));
        let (events, _) = broadcast::channel(128);
        Arc::new(Self {
            rpc,
            realtime,
            device_id: config.device_id,
            identity: config.identity,
            identity_source: StdMutex::new(None),
            can_use_account: config.signed_in_non_anonymous,
            supported: AtomicBool::new(config.server_supports_watch_party),
            enabled: AtomicBool::new(true),
            native_media_authority: AtomicBool::new(false),
            timings: config.timings,
            clock,
            chat,
            inner: Mutex::new(Inner::default()),
            op_lock: Mutex::new(()),
            events,
        })
    }

    /// Lets `create`, `join` and the rejoin read the active profile each time, as upstream
    /// `identity()` does (media servers audit MSP-05).
    pub fn set_identity_source(&self, source: PartyIdentitySource) {
        *self
            .identity_source
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(source);
    }

    /// `PartyRepository.identity()`.
    async fn current_identity(&self) -> PartyIdentity {
        let source = self
            .identity_source
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        match source {
            Some(source) => source().await.unwrap_or_else(|| self.identity.clone()),
            None => self.identity.clone(),
        }
    }

    pub fn require_authoritative_catalog_media(&self) {
        self.native_media_authority.store(true, Ordering::Relaxed);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<PartyRepositoryEvent> {
        self.events.subscribe()
    }

    pub fn chat(&self) -> Arc<PartyChatService> {
        Arc::clone(&self.chat)
    }

    pub fn set_server_supports_watch_party(&self, supported: bool) {
        self.supported.store(supported, Ordering::Relaxed);
        self.emit_state();
    }

    /// Forwards an auth-token change to the active realtime channel (`Realtime.setAuth` ->
    /// channel `access_token` push in supabase-kt 3.4.1).
    pub async fn update_auth(&self, token: Option<String>) {
        let commands = {
            let inner = self.inner.lock().await;
            inner.session.as_ref().map(|session| session.commands.clone())
        };
        if let Some(commands) = commands {
            let _ = commands.send(PartyRealtimeCommand::UpdateAuth(token));
        }
    }

    pub fn is_supported(&self) -> bool {
        self.supported.load(Ordering::Relaxed) && self.enabled.load(Ordering::Relaxed)
    }

    pub fn can_use(&self) -> bool {
        self.is_supported() && self.can_use_account
    }

    pub fn now_ms(&self) -> i64 {
        self.clock
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .now_ms()
    }

    fn clock_mark(&self) -> PartyTimeMark {
        self.clock
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .mark()
    }

    pub async fn snapshot(&self) -> PartyRepositorySnapshot {
        let inner = self.inner.lock().await;
        PartyRepositorySnapshot {
            state: inner.state.clone(),
            playback: inner.playback.clone(),
            shared_stream: inner.shared_stream.clone(),
            enabled: self.enabled.load(Ordering::Relaxed),
            supported: self.supported.load(Ordering::Relaxed),
        }
    }

    fn emit_state(&self) {
        let _ = self.events.send(PartyRepositoryEvent::State);
    }

    fn emit_event(&self, event: PartyEvent) {
        let _ = self.events.send(PartyRepositoryEvent::Event(event));
    }

    fn emit_notice(&self, notice: PartyNotice) {
        let _ = self.events.send(PartyRepositoryEvent::Notice(notice));
    }

    pub async fn preview(&self, code: &str) -> PartyPreview {
        let normalized = normalize_party_code(code);
        match api::preview(self.rpc.as_ref(), &normalized).await {
            Ok(preview) => preview,
            Err(_) => PartyPreview {
                error: Some("network".into()),
                ..Default::default()
            },
        }
    }

    pub async fn refresh_enabled(self: &Arc<Self>) -> Option<bool> {
        if !self.supported.load(Ordering::Relaxed) {
            return None;
        }
        let enabled = api::enabled(self.rpc.as_ref()).await.ok()?;
        self.enabled.store(enabled, Ordering::Relaxed);
        self.emit_state();
        if !enabled {
            self.finish(PartyEvent::Ended).await;
        }
        Some(enabled)
    }

    pub async fn create(self: &Arc<Self>, media: PartyMedia) -> Option<PartyError> {
        self.start(StartMode::Create(Box::new(media))).await
    }

    pub async fn join(self: &Arc<Self>, code: &str) -> Option<PartyError> {
        self.start(StartMode::Join(normalize_party_code(code))).await
    }

    async fn start(self: &Arc<Self>, mode: StartMode) -> Option<PartyError> {
        if !self.is_supported() {
            return Some(PartyError::Unavailable);
        }
        if !self.can_use() {
            return Some(PartyError::SignInRequired);
        }
        // `start`: `mutex.withLock { … }` (`PartyRepository.kt:229-259`).
        let _op = self.op_lock.lock().await;
        {
            let mut inner = self.inner.lock().await;
            inner.state.busy = true;
        }
        self.emit_state();
        let result = self.start_inner(mode).await;
        {
            let mut inner = self.inner.lock().await;
            inner.state.busy = false;
        }
        self.emit_state();
        result
    }

    async fn start_inner(self: &Arc<Self>, mode: StartMode) -> Option<PartyError> {
        let sent_at = self.clock_mark();
        let identity = self.current_identity().await;
        let snapshot = match mode {
            StartMode::Create(media) => api::create(self.rpc.as_ref(), &identity, &media, None).await,
            StartMode::Join(code) => api::join(self.rpc.as_ref(), &code, &identity).await,
        };
        let snapshot = match snapshot {
            Ok(snapshot) => snapshot,
            Err(_) => return Some(PartyError::Network),
        };
        if let Some(error) = party_error_of(snapshot.error.as_deref()) {
            if error == PartyError::Unavailable {
                self.enabled.store(false, Ordering::Relaxed);
                self.emit_state();
            }
            return Some(error);
        }
        let Some(party) = snapshot_to_active(&snapshot) else {
            return Some(PartyError::Network);
        };
        self.stop_session().await;
        {
            let mut clock = self.clock.lock().unwrap_or_else(|error| error.into_inner());
            clock.reset();
            if let Some(server_time) = snapshot.server_time_ms {
                clock.add_sample(server_time, sent_at);
            }
        }
        let playback = snapshot.party.as_ref().and_then(|party| party.playback.clone());
        self.start_session(party, playback).await;
        None
    }

    async fn start_session(self: &Arc<Self>, party: ActiveParty, playback: Option<PartyPlayback>) {
        let member_id = party.member_id.clone();
        let party_id = party.id.clone();
        {
            let mut inner = self.inner.lock().await;
            inner.state = PartyUiState {
                party: Some(party.clone()),
                busy: false,
            };
            inner.playback = playback.filter(|playback| {
                playback.media_key.is_none()
                    || playback.media_key.as_deref() == Some(party.media.key().as_str())
            });
            inner.shared_stream = None;
            inner.local_presence = None;
            inner.ignored_waiting.clear();
            inner.wait_started_at = None;
            inner.resumed_at = None;
            inner.rejoining = false;
        }
        self.chat
            .start(crate::PartyChatRoom {
                party_id: party_id.clone(),
                member_id: member_id.clone(),
                members: party.members.clone(),
            })
            .await;
        let handle = match self.realtime.open(&party_id, &member_id, true).await {
            Ok(handle) => handle,
            Err(_) => return,
        };
        let commands = handle.commands;
        {
            let mut inner = self.inner.lock().await;
            inner.session = Some(SessionHandles {
                commands,
                tasks: Vec::new(),
                persist: None,
                presence: None,
            });
        }
        let repo = Arc::clone(self);
        let event_task = tokio::spawn(async move {
            let mut events = handle.events;
            while let Some(event) = events.recv().await {
                match event {
                    PartyRealtimeEvent::Message { event, payload } => {
                        repo.on_message(&event, payload).await;
                    }
                    PartyRealtimeEvent::Presence { joins, leaves } => {
                        repo.on_presence(joins, leaves).await;
                    }
                    PartyRealtimeEvent::Connected(connected) => {
                        repo.on_connection(connected).await;
                    }
                }
            }
        });
        let heartbeat = tokio::spawn(Arc::clone(self).heartbeat_loop()).abort_handle();
        let clock = tokio::spawn(Arc::clone(self).clock_loop()).abort_handle();
        let coordinator = tokio::spawn(Arc::clone(self).coordinator_loop()).abort_handle();
        let mut inner = self.inner.lock().await;
        if let Some(session) = inner.session.as_mut() {
            session
                .tasks
                .extend([event_task.abort_handle(), heartbeat, clock, coordinator]);
        }
    }

    fn heartbeat_loop(self: Arc<Self>) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(async move {
            loop {
                sleep(self.timings.heartbeat_interval).await;
                let party_id = {
                    let inner = self.inner.lock().await;
                    match inner.state.party.as_ref() {
                        Some(party) => party.id.clone(),
                        None => return,
                    }
                };
                if let Ok(snapshot) = api::heartbeat(self.rpc.as_ref(), &party_id, &self.device_id).await {
                    self.apply_snapshot(&snapshot).await;
                }
            }
        })
    }

    fn clock_loop(self: Arc<Self>) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(async move {
            for _ in 0..self.timings.clock_samples {
                sleep(self.timings.clock_sample_gap).await;
                let sent_at = self.clock_mark();
                if let Ok(server_ms) = api::clock(self.rpc.as_ref()).await {
                    self.clock
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .add_sample(server_ms, sent_at);
                }
            }
        })
    }

    fn coordinator_loop(self: Arc<Self>) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(async move {
            loop {
                sleep(self.timings.coordinator_tick).await;
                let (party, playback) = {
                    let mut inner = self.inner.lock().await;
                    let Some(party) = inner.state.party.clone() else {
                        return;
                    };
                    if !party.connected {
                        continue;
                    }
                    if PartySync::coordinator_id(&party).as_deref() != Some(party.member_id.as_str()) {
                        inner.wait_started_at = None;
                        continue;
                    }
                    let Some(playback) = inner.playback.clone() else {
                        continue;
                    };
                    if playback
                        .media_key
                        .as_deref()
                        .is_some_and(|key| key != party.media.key())
                    {
                        continue;
                    }
                    (party, playback)
                };
                let waiting = {
                    let inner = self.inner.lock().await;
                    PartySync::waiting_member_ids(&party, &inner.ignored_waiting)
                };
                if !playback.paused {
                    let grace_over = {
                        let inner = self.inner.lock().await;
                        inner
                            .resumed_at
                            .map(|resumed| resumed.elapsed() > self.timings.resume_grace)
                            .unwrap_or(true)
                    };
                    if !waiting.is_empty() && grace_over {
                        let position = PartySync::expected_position_ms(&playback, self.now_ms(), 0);
                        self.publish(true, position, playback.rate, true, None, None)
                            .await;
                        let mut inner = self.inner.lock().await;
                        inner.wait_started_at = Some(Instant::now());
                    }
                } else if playback.waiting {
                    let (started, wait_expired) = {
                        let inner = self.inner.lock().await;
                        let started = inner.wait_started_at;
                        let wait_expired = started
                            .map(|started| started.elapsed() > self.timings.wait_limit)
                            .unwrap_or(false);
                        (started, wait_expired)
                    };
                    if started.is_none() {
                        let mut inner = self.inner.lock().await;
                        inner.wait_started_at = Some(Instant::now());
                    }
                    if waiting.is_empty() || wait_expired {
                        let mut inner = self.inner.lock().await;
                        inner.ignored_waiting.extend(waiting);
                        drop(inner);
                        self.publish(false, playback.position_ms, playback.rate, false, None, None)
                            .await;
                    }
                }
            }
        })
    }

    /// Whether the current party is still `party_id`.
    async fn holds_party(&self, party_id: &str) -> bool {
        let inner = self.inner.lock().await;
        inner
            .state
            .party
            .as_ref()
            .is_some_and(|party| party.id == party_id)
    }

    async fn stop_session(&self) {
        let session = {
            let mut inner = self.inner.lock().await;
            let session = inner.session.take();
            inner.state = PartyUiState::default();
            inner.playback = None;
            inner.shared_stream = None;
            inner.local_presence = None;
            inner.ignored_waiting.clear();
            inner.wait_started_at = None;
            inner.resumed_at = None;
            session
        };
        if let Some(session) = session {
            let _ = session.commands.send(PartyRealtimeCommand::Close);
            if let Some(task) = session.persist {
                task.abort();
            }
            if let Some(task) = session.presence {
                task.abort();
            }
            for task in session.tasks {
                task.abort();
            }
        }
        self.chat.stop().await;
        self.emit_state();
    }

    async fn finish(self: &Arc<Self>, event: PartyEvent) {
        self.stop_session().await;
        self.emit_event(event);
    }

    pub async fn leave(self: &Arc<Self>) {
        let _op = self.op_lock.lock().await;
        let party_id = {
            let inner = self.inner.lock().await;
            inner.state.party.as_ref().map(|party| party.id.clone())
        };
        let Some(party_id) = party_id else {
            return;
        };
        self.stop_session().await;
        let _ = api::leave(self.rpc.as_ref(), &party_id, &self.device_id).await;
    }

    /// Local session teardown without a remote leave call (sign-out, server/account switch).
    pub async fn stop(&self) {
        self.stop_session().await;
    }

    pub async fn end(self: &Arc<Self>) {
        let _op = self.op_lock.lock().await;
        let party_id = {
            let inner = self.inner.lock().await;
            inner.state.party.as_ref().map(|party| party.id.clone())
        };
        let Some(party_id) = party_id else {
            return;
        };
        if let Ok(result) = api::end(self.rpc.as_ref(), &party_id, &self.device_id).await
            && result.error.is_none()
        {
            self.stop_session().await;
        }
    }

    pub async fn remove_member(self: &Arc<Self>, member_id: &str) {
        let party_id = {
            let inner = self.inner.lock().await;
            inner.state.party.as_ref().map(|party| party.id.clone())
        };
        let Some(party_id) = party_id else {
            return;
        };
        if let Ok(snapshot) =
            api::remove_member(self.rpc.as_ref(), &party_id, &self.device_id, member_id).await
        {
            self.apply_snapshot(&snapshot).await;
        }
    }

    /// Native confirmation pins the exact connected room and local host ID.
    /// Apply only the acknowledged roster change, never stale playback/media
    /// that might be packaged with the RPC reply.
    pub async fn remove_member_for(
        self: &Arc<Self>,
        room_id: &str,
        host_id: &str,
        target_id: &str,
    ) -> Result<(), PartyError> {
        let eligible = |room: &ActiveParty| {
            room.connected
                && room.is_host()
                && room.id == room_id
                && room.member_id == host_id
                && target_id != host_id
                && !target_id.is_empty()
        };
        {
            let inner = self.inner.lock().await;
            if !inner
                .state
                .party
                .as_ref()
                .is_some_and(|room| eligible(room) && room.member(Some(target_id)).is_some())
            {
                return Err(PartyError::Unavailable);
            }
        }
        let reply = api::remove_member(self.rpc.as_ref(), room_id, &self.device_id, target_id)
            .await
            .map_err(|_| PartyError::Network)?;
        if let Some(error) = crate::party_error_of(reply.error.as_deref()) {
            return Err(error);
        }
        let confirmed = match &reply.party {
            Some(info) => {
                info.id == room_id
                    && info.host_member_id.as_deref() == Some(host_id)
                    && reply.members.iter().any(|m| m.id == host_id)
                    && !reply.members.iter().any(|m| m.id == target_id)
            }
            None => reply.ok == Some(true),
        };
        if !confirmed || reply.ok == Some(false) || reply.member_id.as_deref().is_some_and(|id| id != host_id)
        {
            return Err(PartyError::Network);
        }
        let name = {
            let mut inner = self.inner.lock().await;
            let Some(room) = inner.state.party.as_mut().filter(|room| eligible(room)) else {
                return Err(PartyError::Unavailable);
            };
            let name = room.member(Some(target_id)).map(|m| m.display_name.clone());
            room.members.retain(|member| member.id != target_id);
            room.presence.remove(target_id);
            inner.ignored_waiting.remove(target_id);
            name
        };
        if let Some(name) = name {
            self.emit_event(PartyEvent::MemberLeft(name));
            self.emit_state();
        }
        Ok(())
    }

    pub async fn set_host_only(self: &Arc<Self>, enabled: bool) {
        let party = {
            let mut inner = self.inner.lock().await;
            let Some(party) = inner.state.party.clone() else {
                return;
            };
            if !party.is_host() || party.host_only == enabled {
                return;
            }
            if let Some(current) = inner.state.party.as_mut() {
                current.host_only = enabled;
            }
            party
        };
        self.emit_state();
        let snapshot = api::set_host_only(self.rpc.as_ref(), &party.id, &self.device_id, enabled).await;
        match snapshot {
            Ok(snapshot) if snapshot.party.is_some() => self.apply_snapshot(&snapshot).await,
            _ => {
                let mut inner = self.inner.lock().await;
                if let Some(current) = inner.state.party.as_mut() {
                    current.host_only = party.host_only;
                }
                self.emit_state();
            }
        }
    }

    pub async fn set_sharing(self: &Arc<Self>, enabled: bool) {
        let valid = {
            let mut inner = self.inner.lock().await;
            let Some(party) = inner.state.party.as_mut() else {
                return;
            };
            if !party.is_host() || party.sharing == enabled {
                return;
            }
            party.sharing = enabled;
            true
        };
        if !valid {
            return;
        }
        self.emit_state();
        if !enabled {
            self.send_stream(None).await;
        }
    }

    pub async fn share_stream(self: &Arc<Self>, stream: Option<PartyStream>) {
        // SEC-02 at the sink (fix review RSEC-04): whatever the caller, a stream that is not a
        // shareable web URL, or whose URL carries a credential, is never published; members see
        // no shared stream, as for any stream the host cannot share.
        let stream = stream.filter(|stream| {
            is_shareable_stream_url(&stream.url)
                && !nuvio_core::media_source::url_carries_credential(&stream.url)
        });
        let should_send = {
            let inner = self.inner.lock().await;
            let Some(party) = inner.state.party.as_ref() else {
                return;
            };
            party.is_host() && party.sharing && inner.shared_stream != stream
        };
        if should_send {
            self.send_stream(stream).await;
        }
    }

    async fn send_stream(&self, stream: Option<PartyStream>) {
        let (member_id, commands) = {
            let mut inner = self.inner.lock().await;
            let Some(party) = inner.state.party.as_ref() else {
                return;
            };
            let member_id = party.member_id.clone();
            inner.shared_stream = stream.clone();
            (
                member_id,
                inner.session.as_ref().map(|session| session.commands.clone()),
            )
        };
        let payload = json!({
            "member_id": member_id,
            "stream": stream.map(|stream| serde_json::to_value(stream).unwrap_or(Value::Null)).unwrap_or(Value::Null)
        });
        if let Some(commands) = commands {
            let _ = commands.send(PartyRealtimeCommand::Send {
                event: "stream".into(),
                payload,
            });
        }
        self.emit_state();
    }

    pub async fn publish_playback(self: &Arc<Self>, paused: bool, position_ms: i64, rate: f32) {
        let at = self.now_ms();
        self.publish(paused, position_ms, rate, false, Some(at), None)
            .await;
    }

    /// Publish only if the given connected playback authority still matches the active room.
    /// This keeps asynchronously queued native controls out of a rejoined or changed room.
    pub async fn publish_playback_for(
        self: &Arc<Self>,
        room: &ActiveParty,
        paused: bool,
        position_ms: i64,
        rate: f32,
    ) -> bool {
        self.publish(paused, position_ms, rate, false, None, Some(room))
            .await
    }

    async fn publish(
        self: &Arc<Self>,
        paused: bool,
        position_ms: i64,
        rate: f32,
        waiting: bool,
        at: Option<i64>,
        scope: Option<&ActiveParty>,
    ) -> bool {
        let at = at.unwrap_or_else(|| self.now_ms());
        let (state_payload, commands) = {
            let mut inner = self.inner.lock().await;
            let Some(party) = inner.state.party.clone() else {
                return false;
            };
            if !party.can_control()
                || scope.is_some_and(|expected| {
                    !party.connected
                        || party.id != expected.id
                        || party.member_id != expected.member_id
                        || party.media.key() != expected.media.key()
                })
            {
                return false;
            }
            let current = inner.playback.clone();
            let next = PartyPlayback {
                seq: current.as_ref().map(|playback| playback.seq).unwrap_or(0) + 1,
                member_id: Some(party.member_id.clone()),
                paused,
                position_ms: position_ms.max(0),
                rate: rate.clamp(0.25, 4.0),
                at,
                media_key: Some(party.media.key()),
                waiting,
            };
            if let Some(current) = &current
                && current.paused
                && !paused
            {
                inner.resumed_at = Some(Instant::now());
                if current.waiting && !waiting {
                    let ids = PartySync::waiting_member_ids(&party, &BTreeSet::new());
                    inner.ignored_waiting.extend(ids);
                }
            }
            if !waiting {
                inner.wait_started_at = None;
            }
            inner.playback = Some(next.clone());
            (
                serde_json::to_value(&next).unwrap_or(Value::Null),
                inner.session.as_ref().map(|session| session.commands.clone()),
            )
        };
        if let Some(commands) = commands {
            let _ = commands.send(PartyRealtimeCommand::Send {
                event: "state".into(),
                payload: state_payload,
            });
        }
        self.emit_state();
        self.schedule_persist().await;
        true
    }

    async fn schedule_persist(self: &Arc<Self>) {
        let repo = Arc::clone(self);
        let delay = self.timings.persist_delay;
        let task = tokio::spawn(async move {
            sleep(delay).await;
            let (party_id, playback) = {
                let inner = repo.inner.lock().await;
                let Some(party) = inner.state.party.as_ref() else {
                    return;
                };
                let Some(playback) = inner.playback.clone() else {
                    return;
                };
                (party.id.clone(), playback)
            };
            if let Ok(snapshot) = api::update(
                repo.rpc.as_ref(),
                &party_id,
                &repo.device_id,
                None,
                Some(&playback),
            )
            .await
            {
                repo.apply_snapshot(&snapshot).await;
            }
        });
        let mut inner = self.inner.lock().await;
        if let Some(session) = inner.session.as_mut() {
            if let Some(previous) = session.persist.take() {
                previous.abort();
            }
            session.persist = Some(task.abort_handle());
        }
    }

    /// Confirmed host-only switch. The caller supplies catalog identity, never source information.
    pub async fn publish_catalog_media(
        self: &Arc<Self>,
        expected: &ActiveParty,
        media: PartyMedia,
        paused: bool,
        position_ms: i64,
    ) -> bool {
        let eligible = |room: &ActiveParty| {
            room.connected
                && room.is_host()
                && room.can_control()
                && room.id == expected.id
                && room.member_id == expected.member_id
                && room.media.key() == expected.media.key()
        };
        let key = media.key();
        if key == expected.media.key() {
            return false;
        }
        let playback = {
            let mut inner = self.inner.lock().await;
            if !inner.state.party.as_ref().is_some_and(eligible) {
                return false;
            }
            if let Some(session) = inner.session.as_mut()
                && let Some(persist) = session.persist.take()
            {
                persist.abort();
            }
            PartyPlayback {
                seq: inner.playback.as_ref().map_or(1, |p| p.seq.saturating_add(1)),
                member_id: Some(expected.member_id.clone()),
                paused,
                position_ms: position_ms.max(0),
                rate: 1.0,
                at: self.now_ms(),
                media_key: Some(key.clone()),
                waiting: false,
            }
        };
        let Ok(snapshot) = api::update(
            self.rpc.as_ref(),
            &expected.id,
            &self.device_id,
            Some(&media),
            Some(&playback),
        )
        .await
        else {
            return false;
        };
        if snapshot.error.is_some()
            || snapshot
                .member_id
                .as_deref()
                .is_some_and(|id| id != expected.member_id)
        {
            return false;
        }
        let Some(info) = snapshot.party.filter(|p| {
            p.id == expected.id
                && p.host_member_id.as_deref() == Some(expected.member_id.as_str())
                && p.media.key() == key
        }) else {
            return false;
        };
        let Some(confirmed) = info.playback.filter(|p| {
            p.seq >= playback.seq
                && p.member_id.as_deref() == Some(expected.member_id.as_str())
                && p.media_key.as_deref() == Some(key.as_str())
        }) else {
            return false;
        };
        let changed = {
            let mut inner = self.inner.lock().await;
            if !inner.state.party.as_ref().is_some_and(eligible) {
                return inner.state.party.as_ref().is_some_and(|room| {
                    room.connected
                        && room.is_host()
                        && room.id == expected.id
                        && room.member_id == expected.member_id
                        && room.media.key() == key
                });
            }
            if inner.playback.as_ref().is_some_and(|p| p.seq >= confirmed.seq) {
                return false;
            }
            apply_media_inner(&mut inner, media.clone(), Some(confirmed))
        };
        if changed {
            self.emit_event(PartyEvent::MediaChanged(Box::new(media)));
            self.emit_state();
        }
        changed
    }

    pub async fn publish_media(self: &Arc<Self>, media: PartyMedia, position_ms: i64) {
        let (party_id, next_playback) = {
            let mut inner = self.inner.lock().await;
            let Some(party) = inner.state.party.clone() else {
                return;
            };
            if media == party.media || !party.is_host() {
                return;
            }
            let same_content = media.key() == party.media.key();
            if let Some(current) = inner.state.party.as_mut() {
                current.media = media.clone();
            }
            let next = if same_content {
                inner.playback.clone()
            } else {
                let at = self.now_ms();
                let next = PartyPlayback {
                    seq: inner.playback.as_ref().map(|playback| playback.seq).unwrap_or(0) + 1,
                    member_id: Some(party.member_id.clone()),
                    paused: false,
                    position_ms: position_ms.max(0),
                    rate: 1.0,
                    at,
                    media_key: Some(media.key()),
                    waiting: false,
                };
                inner.playback = Some(next.clone());
                Some(next)
            };
            if let Some(session) = inner.session.as_mut()
                && let Some(persist) = session.persist.take()
            {
                persist.abort();
            }
            (party.id, next)
        };
        self.emit_state();
        if let Ok(snapshot) = api::update(
            self.rpc.as_ref(),
            &party_id,
            &self.device_id,
            Some(&media),
            next_playback.as_ref(),
        )
        .await
        {
            self.apply_snapshot(&snapshot).await;
        }
    }

    pub async fn set_local_status(
        self: &Arc<Self>,
        status: PartyMemberStatus,
        media_key: Option<String>,
        behind_ms: Option<i64>,
    ) {
        let next = PartyPresence {
            member_id: String::new(),
            status,
            media_key,
            behind_ms,
        };
        let (presence, party_id, member_id) = {
            let mut inner = self.inner.lock().await;
            let (party_id, member_id) = {
                let Some(party) = inner.state.party.as_ref() else {
                    return;
                };
                (party.id.clone(), party.member_id.clone())
            };
            let next = PartyPresence {
                member_id: member_id.clone(),
                ..next
            };
            if inner.local_presence.as_ref() == Some(&next) {
                return;
            }
            inner.local_presence = Some(next.clone());
            if status == PartyMemberStatus::Ready {
                inner.ignored_waiting.remove(&member_id);
            }
            if let Some(current) = inner.state.party.as_mut() {
                current.presence.insert(member_id.clone(), next.clone());
            }
            (next, party_id, member_id)
        };
        let _ = (party_id, member_id);
        self.emit_state();
        let repo = Arc::clone(self);
        let delay = self.timings.presence_debounce;
        let task = tokio::spawn(async move {
            sleep(delay).await;
            let commands = {
                let inner = repo.inner.lock().await;
                inner.session.as_ref().map(|session| session.commands.clone())
            };
            if let Some(commands) = commands {
                let _ = commands.send(PartyRealtimeCommand::Send {
                    event: "status".into(),
                    payload: serde_json::to_value(&presence).unwrap_or(Value::Null),
                });
            }
        });
        let mut inner = self.inner.lock().await;
        if let Some(session) = inner.session.as_mut() {
            if let Some(previous) = session.presence.take() {
                previous.abort();
            }
            session.presence = Some(task.abort_handle());
        }
    }

    async fn request_state(&self, party: &ActiveParty) {
        let commands = {
            let inner = self.inner.lock().await;
            inner.session.as_ref().map(|session| session.commands.clone())
        };
        if let Some(commands) = commands {
            let _ = commands.send(PartyRealtimeCommand::Send {
                event: "state_request".into(),
                payload: json!({ "member_id": party.member_id }),
            });
        }
    }

    async fn send_status_event(&self, presence: PartyPresence) {
        let commands = {
            let inner = self.inner.lock().await;
            inner.session.as_ref().map(|session| session.commands.clone())
        };
        if let Some(commands) = commands {
            let _ = commands.send(PartyRealtimeCommand::Send {
                event: "status".into(),
                payload: serde_json::to_value(presence).unwrap_or(Value::Null),
            });
        }
    }

    async fn send_state_event(&self, playback: &PartyPlayback) {
        let commands = {
            let inner = self.inner.lock().await;
            inner.session.as_ref().map(|session| session.commands.clone())
        };
        if let Some(commands) = commands {
            let _ = commands.send(PartyRealtimeCommand::Send {
                event: "state".into(),
                payload: serde_json::to_value(playback).unwrap_or(Value::Null),
            });
        }
    }

    async fn on_connection(self: &Arc<Self>, connected: bool) {
        if !connected {
            let mut inner = self.inner.lock().await;
            if let Some(party) = inner.state.party.as_mut() {
                party.connected = false;
                let own = party.member_id.clone();
                party.presence.retain(|key, _| *key == own);
            }
            drop(inner);
            self.emit_state();
            return;
        }
        let (party, playback, shared_stream) = {
            let mut inner = self.inner.lock().await;
            let Some(party) = inner.state.party.clone() else {
                return;
            };
            if let Some(current) = inner.state.party.as_mut() {
                current.connected = true;
            }
            let party = inner.state.party.clone().unwrap_or(party);
            (party, inner.playback.clone(), inner.shared_stream.clone())
        };
        let own = {
            let inner = self.inner.lock().await;
            inner.local_presence.clone().unwrap_or_else(|| PartyPresence {
                member_id: party.member_id.clone(),
                ..Default::default()
            })
        };
        let (commands, track) = {
            let inner = self.inner.lock().await;
            (
                inner.session.as_ref().map(|session| session.commands.clone()),
                Some(own.clone()),
            )
        };
        if let Some(commands) = commands {
            if let Some(presence) = track {
                let _ = commands.send(PartyRealtimeCommand::Track(presence));
            }
            let _ = commands.send(PartyRealtimeCommand::Send {
                event: "status".into(),
                payload: serde_json::to_value(&own).unwrap_or(Value::Null),
            });
            if let Some(playback) = &playback {
                let _ = commands.send(PartyRealtimeCommand::Send {
                    event: "state".into(),
                    payload: serde_json::to_value(playback).unwrap_or(Value::Null),
                });
            }
            if party.is_host()
                && party.sharing
                && let Some(stream) = &shared_stream
            {
                let _ = commands.send(PartyRealtimeCommand::Send {
                    event: "stream".into(),
                    payload: json!({
                        "member_id": party.member_id,
                        "stream": serde_json::to_value(stream).unwrap_or(Value::Null)
                    }),
                });
            }
        }
        self.request_state(&party).await;
        self.chat.refresh().await;
        self.emit_state();
    }

    async fn on_message(self: &Arc<Self>, event: &str, payload: Value) {
        match event {
            "state" => {
                if let Ok(candidate) = serde_json::from_value::<PartyPlayback>(payload) {
                    let notice = {
                        let mut inner = self.inner.lock().await;
                        accept_inner(&mut inner, candidate)
                    };
                    if let Some(notice) = notice {
                        self.emit_notice(notice);
                    }
                    self.emit_state();
                }
            }
            "state_request" => {
                let party = {
                    let inner = self.inner.lock().await;
                    inner.state.party.clone()
                };
                let Some(party) = party else {
                    return;
                };
                if payload.get("member_id").and_then(Value::as_str) == Some(party.member_id.as_str()) {
                    return;
                }
                let own = {
                    let inner = self.inner.lock().await;
                    inner.local_presence.clone().unwrap_or_else(|| PartyPresence {
                        member_id: party.member_id.clone(),
                        ..Default::default()
                    })
                };
                self.send_status_event(own).await;
                let (sharing, shared_stream, playback) = {
                    let inner = self.inner.lock().await;
                    (
                        party.is_host() && party.sharing,
                        inner.shared_stream.clone(),
                        inner.playback.clone(),
                    )
                };
                if sharing && let Some(stream) = shared_stream {
                    let commands = {
                        let inner = self.inner.lock().await;
                        inner.session.as_ref().map(|session| session.commands.clone())
                    };
                    if let Some(commands) = commands {
                        let _ = commands.send(PartyRealtimeCommand::Send {
                            event: "stream".into(),
                            payload: json!({
                                "member_id": party.member_id,
                                "stream": serde_json::to_value(stream).unwrap_or(Value::Null)
                            }),
                        });
                    }
                }
                if let Some(playback) = playback {
                    self.send_state_event(&playback).await;
                }
            }
            "status" => {
                if let Ok(status) = serde_json::from_value::<PartyPresence>(payload) {
                    let mut inner = self.inner.lock().await;
                    let self_member = {
                        let Some(party) = inner.state.party.as_ref() else {
                            return;
                        };
                        party.member_id.clone()
                    };
                    if status.member_id == self_member {
                        return;
                    }
                    if status.status == PartyMemberStatus::Ready {
                        inner.ignored_waiting.remove(&status.member_id);
                    }
                    if let Some(party) = inner.state.party.as_mut() {
                        party.presence.insert(status.member_id.clone(), status);
                    }
                    drop(inner);
                    self.emit_state();
                }
            }
            "control" => {
                let Some(host_only) = payload.get("host_only").and_then(Value::as_bool) else {
                    return;
                };
                let notify = {
                    let mut inner = self.inner.lock().await;
                    let Some(party) = inner.state.party.as_mut() else {
                        return;
                    };
                    if party.host_only == host_only {
                        return;
                    }
                    party.host_only = host_only;
                    !party.is_host()
                };
                if notify {
                    self.emit_event(PartyEvent::ControlChanged(host_only));
                }
                self.emit_state();
            }
            "member_joined" => {
                self.refresh_members(payload.get("member_id").and_then(Value::as_str))
                    .await;
            }
            "member_left" => {
                self.on_member_left(
                    payload.get("member_id").and_then(Value::as_str),
                    payload.get("reason").and_then(Value::as_str),
                    payload.get("host_member_id").and_then(Value::as_str),
                )
                .await;
            }
            "ended" => {
                if payload.get("reason").and_then(Value::as_str) == Some("disabled") {
                    self.enabled.store(false, Ordering::Relaxed);
                    self.emit_state();
                }
                self.finish(PartyEvent::Ended).await;
            }
            "media" => {
                let Some(media) = payload
                    .get("media")
                    .cloned()
                    .and_then(|value| serde_json::from_value::<PartyMedia>(value).ok())
                else {
                    return;
                };
                let playback = payload
                    .get("playback")
                    .filter(|value| !value.is_null())
                    .cloned()
                    .and_then(|value| serde_json::from_value::<PartyPlayback>(value).ok());
                if self.native_media_authority.load(Ordering::Relaxed) {
                    let hint = {
                        let inner = self.inner.lock().await;
                        inner.state.party.as_ref().is_some_and(|room| {
                            room.connected
                                && media.key() != room.media.key()
                                && playback.as_ref().is_some_and(|p| {
                                    p.member_id.as_deref() == room.host_member_id.as_deref()
                                        && p.media_key.as_deref() == Some(media.key().as_str())
                                        && inner.playback.as_ref().is_none_or(|old| p.seq > old.seq)
                                })
                        })
                    };
                    if hint {
                        self.refresh_members(None).await;
                    }
                } else {
                    self.apply_media(media, playback).await;
                }
            }
            "stream" => {
                let should_accept = {
                    let inner = self.inner.lock().await;
                    let Some(party) = inner.state.party.as_ref() else {
                        return;
                    };
                    !party.is_host()
                        && payload.get("member_id").and_then(Value::as_str) == party.host_member_id.as_deref()
                };
                if !should_accept {
                    return;
                }
                let stream = payload
                    .get("stream")
                    .filter(|value| !value.is_null())
                    .cloned()
                    .and_then(|value| serde_json::from_value::<PartyStream>(value).ok())
                    .filter(|stream| is_shareable_stream_url(&stream.url));
                let mut inner = self.inner.lock().await;
                inner.shared_stream = stream;
                drop(inner);
                self.emit_state();
            }
            "chat" => {
                self.chat.receive(payload).await;
            }
            _ => {}
        }
    }

    async fn on_presence(
        &self,
        joins: std::collections::BTreeMap<String, PartyPresence>,
        leaves: std::collections::BTreeMap<String, PartyPresence>,
    ) {
        let (party_id, request_party) = {
            let mut inner = self.inner.lock().await;
            let (member_id, id, mut presence) = {
                let Some(party) = inner.state.party.as_ref() else {
                    return;
                };
                (party.member_id.clone(), party.id.clone(), party.presence.clone())
            };
            let left: Vec<String> = leaves
                .keys()
                .filter(|key| *key != &member_id && !joins.contains_key(*key))
                .cloned()
                .collect();
            for key in &left {
                presence.remove(key);
            }
            for (key, value) in &joins {
                if key == &member_id || presence.contains_key(key) {
                    continue;
                }
                let mut decoded = value.clone();
                decoded.member_id = key.clone();
                if decoded.status == PartyMemberStatus::Ready {
                    inner.ignored_waiting.remove(key);
                }
                presence.insert(key.clone(), decoded);
            }
            let request_party = if left.is_empty() {
                None
            } else {
                inner.state.party.as_ref().cloned()
            };
            if let Some(party) = inner.state.party.as_mut() {
                party.presence = presence;
            }
            (id, request_party)
        };
        let _ = party_id;
        self.emit_state();
        if let Some(party) = request_party {
            self.request_state(&party).await;
        }
    }

    async fn on_member_left(
        self: &Arc<Self>,
        member_id: Option<&str>,
        reason: Option<&str>,
        host_member_id: Option<&str>,
    ) {
        let Some(member_id) = member_id else {
            return;
        };
        let left_name = {
            let mut inner = self.inner.lock().await;
            let Some(party) = inner.state.party.as_mut() else {
                return;
            };
            if member_id == party.member_id {
                drop(inner);
                if reason == Some("removed") {
                    self.finish(PartyEvent::Removed).await;
                } else {
                    self.rejoin_or_finish().await;
                }
                return;
            }
            let name = party
                .member(Some(member_id))
                .map(|member| member.display_name.clone());
            if party.host_member_id.as_deref() == Some(member_id) {
                inner.shared_stream = None;
            }
            if let Some(current) = inner.state.party.as_mut() {
                current.members.retain(|member| member.id != member_id);
                current.presence.remove(member_id);
                if let Some(host) = host_member_id {
                    current.host_member_id = Some(host.to_owned());
                }
            }
            inner.ignored_waiting.remove(member_id);
            name
        };
        if let Some(name) = left_name {
            self.emit_event(PartyEvent::MemberLeft(name));
        }
        self.emit_state();
    }

    async fn refresh_members(self: &Arc<Self>, announce_member_id: Option<&str>) {
        let (party_id, self_member) = {
            let inner = self.inner.lock().await;
            let Some(party) = inner.state.party.as_ref() else {
                return;
            };
            (party.id.clone(), party.member_id.clone())
        };
        let snapshot = match api::heartbeat(self.rpc.as_ref(), &party_id, &self.device_id).await {
            Ok(snapshot) => snapshot,
            Err(_) => return,
        };
        self.apply_snapshot(&snapshot).await;
        if let Some(announce_member_id) = announce_member_id
            && announce_member_id != self_member
        {
            let name = {
                let inner = self.inner.lock().await;
                inner
                    .state
                    .party
                    .as_ref()
                    .and_then(|party| party.member(Some(announce_member_id)))
                    .map(|member| member.display_name.clone())
            };
            if let Some(name) = name {
                self.emit_event(PartyEvent::MemberJoined(name));
            }
        }
    }

    async fn apply_snapshot(self: &Arc<Self>, snapshot: &PartySnapshot) {
        match snapshot.error.as_deref() {
            None => {}
            Some("not_member") => {
                self.rejoin_or_finish().await;
                return;
            }
            Some("party_ended") => {
                self.finish(PartyEvent::Ended).await;
                return;
            }
            Some(_) => return,
        }
        let Some(info) = snapshot.party.clone() else {
            return;
        };
        let (changed_media, media) = {
            let mut inner = self.inner.lock().await;
            let old_seq = inner.playback.as_ref().map(|p| p.seq);
            let Some(party) = inner.state.party.as_mut() else {
                return;
            };
            let old_key = party.media.key();
            if self.native_media_authority.load(Ordering::Relaxed)
                && (party.id != info.id
                    || snapshot
                        .member_id
                        .as_deref()
                        .is_some_and(|id| id != party.member_id)
                    || (info.media.key() != old_key
                        && info.playback.as_ref().is_none_or(|p| {
                            p.media_key.as_deref() != Some(info.media.key().as_str())
                                || p.member_id.as_deref() != info.host_member_id.as_deref()
                                || old_seq.is_some_and(|seq| p.seq <= seq)
                        })))
            {
                return;
            }
            party.members = snapshot.members.clone();
            party.host_member_id = info.host_member_id.clone();
            party.max_members = info.max_members;
            party.host_only = info.host_only;
            let member_ids: BTreeSet<String> = party.members.iter().map(|member| member.id.clone()).collect();
            party.presence.retain(|key, _| member_ids.contains(key));
            let changed = info.media.key() != old_key;
            if let Some(playback) = info.playback.clone() {
                if changed {
                    let _ = apply_media_inner(&mut inner, info.media.clone(), Some(playback.clone()));
                } else {
                    let _ = accept_inner(&mut inner, playback.clone());
                }
            } else if changed {
                let _ = apply_media_inner(&mut inner, info.media.clone(), None);
            }
            (changed, info.media.clone())
        };
        if changed_media {
            self.emit_event(PartyEvent::MediaChanged(Box::new(media)));
        }
        self.emit_state();
    }

    async fn apply_media(&self, media: PartyMedia, playback: Option<PartyPlayback>) {
        let mut inner = self.inner.lock().await;
        let changed = apply_media_inner(&mut inner, media.clone(), playback);
        drop(inner);
        if changed {
            self.emit_event(PartyEvent::MediaChanged(Box::new(media)));
        }
        self.emit_state();
    }

    async fn rejoin_or_finish(self: &Arc<Self>) {
        // `val party = _state.value.party ?: return`: the rejoin belongs to this party.
        let party_id = {
            let mut inner = self.inner.lock().await;
            let Some(party_id) = inner.state.party.as_ref().map(|party| party.id.clone()) else {
                return;
            };
            if inner.rejoining {
                return;
            }
            inner.rejoining = true;
            party_id
        };
        let repo = Arc::clone(self);
        let fut = Arc::clone(&repo).rejoin_or_finish_now(party_id);
        tokio::spawn(async move {
            fut.await;
            let mut inner = repo.inner.lock().await;
            inner.rejoining = false;
        });
    }

    fn rejoin_or_finish_now(
        self: Arc<Self>,
        party_id: String,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(async move {
            // `mutex.withLock { if (_state.value.party?.id != party.id) return@withLock … }`
            // (`PartyRepository.kt:598-626`, fix review RMSP-01).
            let _op = self.op_lock.lock().await;
            let party = {
                let inner = self.inner.lock().await;
                inner.state.party.clone()
            };
            let Some(party) = party.filter(|party| party.id == party_id) else {
                return;
            };
            let identity = self.current_identity().await;
            let snapshot = api::join(self.rpc.as_ref(), &normalize_party_code(&party.code), &identity).await;
            // `stop()` (sign-out, server switch) does not wait for the lock: a party it ended while
            // the request was out stays ended.
            if !self.holds_party(&party_id).await {
                return;
            }
            let snapshot = match snapshot {
                Ok(snapshot) => snapshot,
                Err(_) => {
                    // `runRemote` gives null, so upstream takes the `rejoined == null` branch and
                    // announces the end (media servers audit MSP-06).
                    self.stop_session().await;
                    self.emit_event(PartyEvent::Ended);
                    return;
                }
            };
            let rejoined = if snapshot.error.is_none() {
                snapshot_to_active(&snapshot)
            } else {
                None
            };
            let Some(rejoined) = rejoined else {
                self.stop_session().await;
                self.emit_event(if snapshot.error.as_deref() == Some("removed") {
                    PartyEvent::Removed
                } else {
                    PartyEvent::Ended
                });
                return;
            };
            if rejoined.member_id == party.member_id {
                let mut inner = self.inner.lock().await;
                if let Some(current) = inner.state.party.as_mut() {
                    current.members = rejoined.members;
                    current.host_member_id = rejoined.host_member_id;
                }
                drop(inner);
                self.emit_state();
                return;
            }
            let playback = {
                let inner = self.inner.lock().await;
                inner.playback.clone()
            };
            self.stop_session().await;
            self.start_session(rejoined, playback).await;
        })
    }
}

fn snapshot_to_active(snapshot: &PartySnapshot) -> Option<ActiveParty> {
    let info = snapshot.party.as_ref()?;
    let member_id = snapshot.member_id.clone()?;
    Some(ActiveParty {
        id: info.id.clone(),
        code: info.code.clone(),
        member_id,
        host_member_id: info.host_member_id.clone(),
        members: snapshot.members.clone(),
        presence: Default::default(),
        media: info.media.clone(),
        max_members: info.max_members,
        connected: false,
        host_only: info.host_only,
        sharing: false,
    })
}

fn accept_inner(inner: &mut Inner, candidate: PartyPlayback) -> Option<PartyNotice> {
    let party = inner.state.party.as_ref()?.clone();
    if candidate
        .media_key
        .as_deref()
        .is_some_and(|key| key != party.media.key())
    {
        return None;
    }
    if party.host_only && candidate.member_id.as_deref() != party.host_member_id.as_deref() {
        return None;
    }
    if !PartySync::is_newer(&candidate, inner.playback.as_ref()) {
        return None;
    }
    let current = inner.playback.clone();
    if let Some(current) = &current
        && current.paused
        && !candidate.paused
    {
        inner.resumed_at = Some(Instant::now());
        if current.waiting {
            let ids = PartySync::waiting_member_ids(&party, &BTreeSet::new());
            inner.ignored_waiting.extend(ids);
        }
    }
    let action = PartySync::action_of(current.as_ref(), &candidate);
    inner.playback = Some(candidate.clone());
    if candidate.member_id.as_deref() == Some(party.member_id.as_str()) {
        return None;
    }
    let action = action?;
    let name = party.member(candidate.member_id.as_deref())?.display_name.clone();
    Some(PartyNotice {
        name,
        action,
        position_ms: candidate.position_ms,
        rate: candidate.rate,
    })
}

fn apply_media_inner(inner: &mut Inner, media: PartyMedia, playback: Option<PartyPlayback>) -> bool {
    let Some(party) = inner.state.party.as_mut() else {
        return false;
    };
    let changed = media.key() != party.media.key();
    party.media = media.clone();
    if changed {
        inner.playback = playback.filter(|playback| {
            playback.media_key.is_none() || playback.media_key.as_deref() == Some(media.key().as_str())
        });
        if inner
            .shared_stream
            .as_ref()
            .is_some_and(|stream| stream.media_key != media.key())
        {
            inner.shared_stream = None;
        }
        inner.ignored_waiting.clear();
        inner.wait_started_at = None;
    } else if let Some(playback) = playback {
        let _ = accept_inner(inner, playback);
    }
    changed
}
