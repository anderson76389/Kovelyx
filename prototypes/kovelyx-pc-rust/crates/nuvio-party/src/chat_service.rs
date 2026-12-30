//! Stateful `PartyChat` (`PartyChat.kt`): optimistic send, retry, history sync, unread count.

use std::collections::BTreeSet;
use std::sync::Arc;

use rand::Rng;
use serde_json::Value;
use tokio::sync::{Mutex, broadcast};

use crate::api::{self, PartyRpc};
use crate::chat::{
    PARTY_CHAT_CLIENT_ID_ALPHABET, PARTY_CHAT_CLIENT_ID_LENGTH, PARTY_CHAT_HISTORY_LIMIT,
    PARTY_CHAT_MAX_LENGTH, PARTY_CHAT_MESSAGE_LIMIT, PartyChatMessage, PartyChatRoom, PartyChatStatus,
    merge_party_chat,
};
use crate::models::{PartyChatPayload, PartyMember};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartyChatSnapshot {
    pub messages: Vec<PartyChatMessage>,
    pub unread: usize,
    pub draft: String,
}

struct ChatInner {
    room: Option<PartyChatRoom>,
    own_member_ids: BTreeSet<String>,
    loaded: bool,
    open: bool,
    messages: Vec<PartyChatMessage>,
    unread: usize,
    draft: String,
}

pub struct PartyChatService {
    rpc: Arc<dyn PartyRpc>,
    device_id: String,
    now_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
    sync_lock: Mutex<()>,
    inner: Mutex<ChatInner>,
    events: broadcast::Sender<()>,
}

impl PartyChatService {
    pub fn new(
        rpc: Arc<dyn PartyRpc>,
        device_id: impl Into<String>,
        now_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        Self {
            rpc,
            device_id: device_id.into(),
            now_ms,
            sync_lock: Mutex::new(()),
            events: broadcast::channel(32).0,
            inner: Mutex::new(ChatInner {
                room: None,
                own_member_ids: BTreeSet::new(),
                loaded: false,
                open: false,
                messages: Vec::new(),
                unread: 0,
                draft: String::new(),
            }),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<()> {
        self.events.subscribe()
    }

    fn emit_change(&self) {
        let _ = self.events.send(());
    }

    pub async fn snapshot(&self) -> PartyChatSnapshot {
        let inner = self.inner.lock().await;
        PartyChatSnapshot {
            messages: inner.messages.clone(),
            unread: inner.unread,
            draft: inner.draft.clone(),
        }
    }

    pub async fn set_open(&self, open: bool) {
        let mut inner = self.inner.lock().await;
        inner.open = open;
        if open {
            inner.unread = 0;
        }
        drop(inner);
        self.emit_change();
    }

    /// Locally acknowledges the rendered room chat without opening a subscription.
    pub async fn mark_read(&self) {
        let mut inner = self.inner.lock().await;
        if inner.unread == 0 {
            return;
        }
        inner.unread = 0;
        drop(inner);
        self.emit_change();
    }

    pub async fn set_draft(&self, draft: impl Into<String>) {
        self.inner.lock().await.draft = draft.into();
        self.emit_change();
    }

    pub async fn start(&self, room: PartyChatRoom) {
        {
            let mut inner = self.inner.lock().await;
            if inner
                .room
                .as_ref()
                .is_some_and(|current| current.party_id != room.party_id)
            {
                reset_inner(&mut inner);
            }
            inner.own_member_ids.insert(room.member_id.clone());
            inner.room = Some(room);
        }
        self.sync().await;
        self.emit_change();
    }

    pub async fn stop(&self) {
        let mut inner = self.inner.lock().await;
        reset_inner(&mut inner);
        drop(inner);
        self.emit_change();
    }

    pub async fn send(&self, text: &str) {
        self.send_inner(None, text).await;
    }

    /// The caller already bound this explicit submission to one room member.
    pub async fn send_for(&self, party_id: &str, member_id: &str, text: &str) -> bool {
        self.send_inner(Some((party_id, member_id)), text).await
    }

    async fn send_inner(&self, expected: Option<(&str, &str)>, text: &str) -> bool {
        let body = text
            .trim()
            .chars()
            .take(PARTY_CHAT_MAX_LENGTH)
            .collect::<String>();
        if body.is_empty() {
            return false;
        }
        let (target, message) = {
            let mut inner = self.inner.lock().await;
            let Some(room) = inner.room.clone().filter(|room| {
                expected.is_none_or(|(party, member)| room.party_id == party && room.member_id == member)
            }) else {
                return false;
            };
            let member = room
                .members
                .iter()
                .find(|member| member.id == room.member_id)
                .cloned()
                .unwrap_or_else(|| PartyMember {
                    id: room.member_id.clone(),
                    display_name: String::new(),
                    ..Default::default()
                });
            let client_id = new_client_id();
            let message = PartyChatMessage {
                key: client_id.clone(),
                id: None,
                member_id: room.member_id.clone(),
                name: member.display_name,
                avatar_url: member.avatar_url,
                avatar_color: member.avatar_color,
                body,
                sent_at: (self.now_ms)(),
                mine: true,
                client_id: Some(client_id),
                status: PartyChatStatus::Sending,
            };
            inner.messages.push(message.clone());
            (room.party_id, message)
        };
        self.emit_change();
        self.deliver(target, message, expected.is_some()).await;
        true
    }

    pub async fn retry(&self, key: &str) {
        let (target, message) = {
            let mut inner = self.inner.lock().await;
            let Some(room) = inner.room.clone() else {
                return;
            };
            let Some(message) = inner
                .messages
                .iter_mut()
                .find(|message| message.key == key && message.status == PartyChatStatus::Failed)
            else {
                return;
            };
            message.status = PartyChatStatus::Sending;
            (room.party_id, message.clone())
        };
        self.emit_change();
        self.deliver(target, message, false).await;
    }

    pub async fn refresh(&self) {
        self.sync().await;
        let messages: Vec<(String, PartyChatMessage)> = {
            let mut inner = self.inner.lock().await;
            let Some(room) = inner.room.clone() else {
                return;
            };
            let mut result = Vec::new();
            for message in &mut inner.messages {
                if message.status == PartyChatStatus::Failed {
                    message.status = PartyChatStatus::Sending;
                    result.push((room.party_id.clone(), message.clone()));
                }
            }
            result
        };
        for (target, message) in messages {
            self.deliver(target, message, false).await;
        }
    }

    pub async fn receive(&self, payload: Value) {
        if self.inner.lock().await.room.is_none() {
            return;
        }
        let Ok(payload) = serde_json::from_value::<PartyChatPayload>(payload) else {
            return;
        };
        self.apply(vec![payload], false, true).await;
    }

    async fn sync(&self) {
        let _guard = self.sync_lock.lock().await;
        let (target, after) = {
            let inner = self.inner.lock().await;
            let Some(room) = inner.room.as_ref() else {
                return;
            };
            let after = if inner.loaded {
                inner.messages.iter().rev().find_map(|message| message.id)
            } else {
                None
            };
            (room.party_id.clone(), after)
        };
        let Ok(history) = api::list_messages(self.rpc.as_ref(), &target, &self.device_id, after).await else {
            return;
        };
        {
            let inner = self.inner.lock().await;
            if inner.room.as_ref().map(|room| room.party_id.as_str()) != Some(target.as_str()) {
                return;
            }
        }
        if history.error.is_some() {
            return;
        }
        let (first_load, replace_older) = {
            let mut inner = self.inner.lock().await;
            let first = !inner.loaded;
            inner.loaded = true;
            (
                first,
                after.is_some() && history.messages.len() >= PARTY_CHAT_HISTORY_LIMIT,
            )
        };
        self.apply(history.messages, replace_older, !first_load).await;
    }

    async fn deliver(&self, target: String, message: PartyChatMessage, scoped: bool) {
        let member = scoped.then_some(message.member_id.as_str());
        let current = |inner: &ChatInner| {
            inner.room.as_ref().is_some_and(|room| {
                room.party_id == target && member.is_none_or(|member| room.member_id == member)
            })
        };
        if scoped && !current(&*self.inner.lock().await) {
            return;
        }
        let result = api::send_message(
            self.rpc.as_ref(),
            &target,
            &self.device_id,
            &message.body,
            message.client_id.as_deref().unwrap_or(&message.key),
        )
        .await;
        let Some(sent) = result.ok().and_then(|result| result.message) else {
            let mut inner = self.inner.lock().await;
            if !current(&inner) {
                return;
            }
            for current in &mut inner.messages {
                if current.key == message.key && current.id.is_none() {
                    current.status = PartyChatStatus::Failed;
                }
            }
            drop(inner);
            self.emit_change();
            return;
        };
        self.apply_scoped(vec![sent], false, false, Some((&target, member)))
            .await;
    }

    async fn apply(&self, payloads: Vec<PartyChatPayload>, replace_older: bool, notify: bool) {
        self.apply_scoped(payloads, replace_older, notify, None).await;
    }

    async fn apply_scoped(
        &self,
        payloads: Vec<PartyChatPayload>,
        replace_older: bool,
        notify: bool,
        scope: Option<(&str, Option<&str>)>,
    ) {
        let mut inner = self.inner.lock().await;
        if scope.is_some_and(|(target, member)| {
            inner.room.as_ref().is_none_or(|room| {
                room.party_id != target || member.is_some_and(|member| room.member_id != member)
            })
        }) {
            return;
        }
        let incoming: Vec<PartyChatMessage> = payloads
            .iter()
            .map(|payload| payload.to_message(&inner.own_member_ids))
            .collect();
        let result = merge_party_chat(
            &inner.messages,
            &incoming,
            replace_older,
            PARTY_CHAT_MESSAGE_LIMIT,
        );
        inner.messages = result.messages;
        if notify && !inner.open {
            let from_others = result.added.iter().filter(|message| !message.mine).count();
            inner.unread = inner.unread.saturating_add(from_others);
        }
        // Publish the chat message and its unread increment as one snapshot.
        drop(inner);
        self.emit_change();
    }
}

fn reset_inner(inner: &mut ChatInner) {
    inner.room = None;
    inner.own_member_ids.clear();
    inner.loaded = false;
    inner.messages.clear();
    inner.unread = 0;
    inner.draft.clear();
}

fn new_client_id() -> String {
    let alphabet: Vec<char> = PARTY_CHAT_CLIENT_ID_ALPHABET.chars().collect();
    let mut rng = rand::rng();
    (0..PARTY_CHAT_CLIENT_ID_LENGTH)
        .map(|_| alphabet[rng.random_range(0..alphabet.len())])
        .collect()
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::{Value, json};

    use super::*;
    use crate::api::PartyTransportError;

    struct FlowRpc {
        requests: Mutex<Vec<(String, Value)>>,
        retry_calls: AtomicUsize,
    }

    impl FlowRpc {
        fn new() -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                retry_calls: AtomicUsize::new(0),
            }
        }
    }

    impl PartyRpc for FlowRpc {
        fn rpc<'a>(
            &'a self,
            function: &'a str,
            params: Value,
        ) -> Pin<Box<dyn Future<Output = Result<Value, PartyTransportError>> + Send + 'a>> {
            Box::pin(async move {
                self.requests
                    .lock()
                    .unwrap()
                    .push((function.to_owned(), params.clone()));
                match function {
                    "watch_party_list_messages" => Ok(json!({ "messages": [
                        { "id": 1, "member_id": "m2", "name": "B", "body": "hi", "sent_at": 100 }
                    ] })),
                    "watch_party_send_message" => {
                        let body = params["p_body"].as_str().unwrap_or("");
                        let client_id = params["p_client_id"].as_str().unwrap_or("");
                        if body == "hello" {
                            Ok(json!({ "message": {
                                "id": 2, "member_id": "m1", "name": "Aju", "body": "hello",
                                "client_id": client_id, "sent_at": 200, "mine": true
                            } }))
                        } else if body == "retry" {
                            if self.retry_calls.fetch_add(1, Ordering::SeqCst) == 0 {
                                Err(PartyTransportError::Network)
                            } else {
                                Ok(json!({ "message": {
                                    "id": 3, "member_id": "m1", "name": "Aju", "body": "retry",
                                    "client_id": client_id, "sent_at": 300, "mine": true
                                } }))
                            }
                        } else {
                            Err(PartyTransportError::Network)
                        }
                    }
                    _ => Err(PartyTransportError::Network),
                }
            })
        }
    }

    fn room() -> PartyChatRoom {
        PartyChatRoom {
            party_id: "party-1".into(),
            member_id: "m1".into(),
            members: vec![
                PartyMember {
                    id: "m1".into(),
                    display_name: "Aju".into(),
                    ..Default::default()
                },
                PartyMember {
                    id: "m2".into(),
                    display_name: "B".into(),
                    ..Default::default()
                },
            ],
        }
    }

    #[tokio::test]
    async fn bound_chat_rejects_stale_room_and_member_before_submitting() {
        let rpc = Arc::new(FlowRpc::new());
        let service =
            PartyChatService::new(Arc::clone(&rpc) as Arc<dyn PartyRpc>, "device", Arc::new(|| 200));
        service.start(room()).await;
        assert!(!service.send_for("old-room", "m1", "hello").await);
        assert!(!service.send_for("party-1", "old-member", "hello").await);
        assert!(service.send_for("party-1", "m1", "hello").await);
        service.stop().await;
        assert!(!service.send_for("party-1", "m1", "hello").await);
        let requests = rpc.requests.lock().unwrap();
        let sent: Vec<_> = requests
            .iter()
            .filter(|(op, _)| op == "watch_party_send_message")
            .collect();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1["p_body"], "hello");
        assert_eq!(sent[0].1["p_party_id"], "party-1");
    }

    #[tokio::test]
    async fn chat_sync_send_retry_and_unread_flow() {
        let rpc = Arc::new(FlowRpc::new());
        let service =
            PartyChatService::new(Arc::clone(&rpc) as Arc<dyn PartyRpc>, "device", Arc::new(|| 200));
        service.start(room()).await;
        let snapshot = service.snapshot().await;
        assert_eq!(snapshot.messages.len(), 1);
        assert_eq!(snapshot.unread, 0);
        service.set_open(false).await;
        service
            .receive(json!({ "id": 10, "member_id": "m2", "name": "B", "body": "new", "sent_at": 150 }))
            .await;
        assert_eq!(service.snapshot().await.unread, 1);
        service.mark_read().await;
        assert_eq!(service.snapshot().await.unread, 0);
        service.set_open(true).await;
        assert_eq!(service.snapshot().await.unread, 0);

        service.send("hello").await;
        let snapshot = service.snapshot().await;
        assert_eq!(snapshot.messages.len(), 3);
        let hello = snapshot
            .messages
            .iter()
            .find(|message| message.body == "hello")
            .unwrap();
        assert!(hello.is_sent());
        assert_eq!(hello.id, Some(2));

        // Failed delivery stays pending/failed; retry sends it again.
        service.send("retry").await;
        let failed = service
            .snapshot()
            .await
            .messages
            .iter()
            .find(|message| message.body == "retry")
            .unwrap()
            .clone();
        assert_eq!(failed.status, PartyChatStatus::Failed);
        service.retry(&failed.key).await;
        let retried = service
            .snapshot()
            .await
            .messages
            .into_iter()
            .find(|message| message.body == "retry")
            .unwrap();
        assert_eq!(retried.status, PartyChatStatus::Sent);
        assert_eq!(retried.id, Some(3));

        service
            .receive(json!({ "id": 4, "member_id": "m2", "name": "B", "body": "yo", "sent_at": 400 }))
            .await;
        let snapshot = service.snapshot().await;
        assert!(snapshot.messages.iter().any(|message| message.body == "yo"));
        assert_eq!(snapshot.unread, 0); // open chat
        let requests = rpc.requests.lock().unwrap();
        assert_eq!(requests[0].0, "watch_party_list_messages");
        assert_eq!(requests[1].0, "watch_party_send_message");
        assert_eq!(requests[1].1["p_body"], "hello");
    }
}
