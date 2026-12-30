//! Fix review RMSP-01 (2026-12-18) regression tests. Since MSP-08 (`0bd964f`) a create/join inside
//! a party keeps the same repository, so a rejoin of the old party that is still waiting on the
//! network must not end or replace what the user did since. Upstream `PartyRepository` runs
//! `start`, `leave`, `end` and `rejoinOrFinish` under one `mutex` and re-checks the party id
//! (`PartyRepository.kt:134-150, 229-259, 598-626`). In-memory mocks only: no backend, account,
//! token or network is used.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use nuvio_party::*;

const OLD_CODE: &str = "ABC234";
const NEW_CODE: &str = "DEF567";

/// How the second (stale) join of the old party ends once the test releases it.
#[derive(Clone, Copy, PartialEq)]
enum StaleRejoin {
    /// A request sent on a connection that died: no reply.
    FailsOnTheNetwork,
    /// The backend registers the seat again under a new member id.
    RegistersANewMember,
}

struct Rpc {
    stale: StaleRejoin,
    gate: Notify,
    old_joins: Mutex<u32>,
    calls: Mutex<Vec<String>>,
}

impl Rpc {
    fn new(stale: StaleRejoin) -> Arc<Self> {
        Arc::new(Self {
            stale,
            gate: Notify::new(),
            old_joins: Mutex::new(0),
            calls: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self, function: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|name| *name == function)
            .count()
    }
}

fn snapshot(party_id: &str, code: &str, member_id: &str) -> Value {
    json!({
        "party": {
            "id": party_id,
            "code": code,
            "host_member_id": "host",
            "host_only": false,
            "media": { "type": "movie", "meta_id": "tt1", "meta_type": "movie" },
            "max_members": 8
        },
        "members": [
            { "id": "host", "display_name": "Host" },
            { "id": member_id, "display_name": "Guest" }
        ],
        "member_id": member_id,
        "server_time_ms": 1_000_000
    })
}

impl PartyRpc for Rpc {
    fn rpc<'a>(
        &'a self,
        function: &'a str,
        params: Value,
    ) -> Pin<Box<dyn Future<Output = Result<Value, PartyTransportError>> + Send + 'a>> {
        Box::pin(async move {
            self.calls.lock().unwrap().push(function.to_owned());
            match function {
                "watch_party_join" => {
                    let code = params["p_code"].as_str().unwrap_or_default().to_owned();
                    if code == OLD_CODE {
                        let first = {
                            let mut joins = self.old_joins.lock().unwrap();
                            *joins += 1;
                            *joins == 1
                        };
                        if first {
                            return Ok(snapshot("p-old", OLD_CODE, "m-old"));
                        }
                        self.gate.notified().await;
                        return match self.stale {
                            StaleRejoin::FailsOnTheNetwork => Err(PartyTransportError::Network),
                            StaleRejoin::RegistersANewMember => Ok(snapshot("p-old", OLD_CODE, "m-old-2")),
                        };
                    }
                    Ok(snapshot("p-new", NEW_CODE, "m-new"))
                }
                "watch_party_clock" => Ok(json!(1_000_000)),
                _ => Ok(json!({ "ok": true })),
            }
        })
    }
}

#[derive(Default)]
struct Realtime {
    channels: Mutex<BTreeMap<String, UnboundedSender<PartyRealtimeEvent>>>,
}

impl PartyRealtime for Realtime {
    fn open<'a>(
        &'a self,
        party_id: &'a str,
        _member_id: &'a str,
        _presence_enabled: bool,
    ) -> Pin<Box<dyn Future<Output = Result<PartyRealtimeHandle, PartyTransportError>> + Send + 'a>> {
        Box::pin(async move {
            let (events_tx, events) = unbounded_channel();
            let (commands, mut commands_rx) = unbounded_channel();
            let _ = events_tx.send(PartyRealtimeEvent::Connected(true));
            self.channels
                .lock()
                .unwrap()
                .insert(party_id.to_owned(), events_tx);
            tokio::spawn(async move { while commands_rx.recv().await.is_some() {} });
            Ok(PartyRealtimeHandle { events, commands })
        })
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

/// The user is in party A; the realtime channel reports this member gone (not removed), so a
/// rejoin of A starts and waits on the network.
async fn in_party_a_with_a_rejoin_waiting(stale: StaleRejoin) -> (Arc<Rpc>, Arc<PartyRepository>) {
    let rpc = Rpc::new(stale);
    let realtime = Arc::new(Realtime::default());
    let repo = PartyRepository::new(
        Arc::clone(&rpc) as Arc<dyn PartyRpc>,
        Arc::clone(&realtime) as Arc<dyn PartyRealtime>,
        PartyRepositoryConfig {
            device_id: "device-guest".into(),
            identity: PartyIdentity::from_profile("device-guest", Some("Guest"), None, None, Some(1)),
            signed_in_non_anonymous: true,
            server_supports_watch_party: true,
            timings: PartyTimings::default(),
        },
    );
    assert_eq!(repo.join(OLD_CODE).await, None);
    assert_eq!(party_id(&repo).await.as_deref(), Some("p-old"));
    let old_channel = realtime.channels.lock().unwrap().get("p-old").cloned().unwrap();
    old_channel
        .send(PartyRealtimeEvent::Message {
            event: "member_left".into(),
            payload: json!({ "member_id": "m-old" }),
        })
        .unwrap();
    wait_until(|| async { *rpc.old_joins.lock().unwrap() == 2 }).await;
    (rpc, repo)
}

async fn party_id(repo: &PartyRepository) -> Option<String> {
    repo.snapshot().await.state.party.map(|party| party.id)
}

/// Joining party B while the rejoin of A is out: the stale rejoin fails on the network and ends
/// A, then the join of B runs; the user ends up in B (before the fix, the late failure stopped B's
/// session and announced "party ended").
#[tokio::test]
async fn a_stale_rejoin_of_the_old_party_never_ends_the_party_joined_since() {
    let (rpc, repo) = in_party_a_with_a_rejoin_waiting(StaleRejoin::FailsOnTheNetwork).await;
    let join = tokio::spawn({
        let repo = Arc::clone(&repo);
        async move { repo.join(NEW_CODE).await }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    rpc.gate.notify_one();
    assert_eq!(join.await.unwrap(), None);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(party_id(&repo).await.as_deref(), Some("p-new"));
}

/// Leaving while the rejoin of A is out: the rejoin registers a new seat first, then the leave
/// stops it and tells the backend; the user stays out of A (before the fix, the late rejoin put
/// the user back into the party they had left).
#[tokio::test]
async fn a_stale_rejoin_never_brings_back_a_party_the_user_left() {
    let (rpc, repo) = in_party_a_with_a_rejoin_waiting(StaleRejoin::RegistersANewMember).await;
    let leave = tokio::spawn({
        let repo = Arc::clone(&repo);
        async move { repo.leave().await }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    rpc.gate.notify_one();
    leave.await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(party_id(&repo).await, None);
    assert_eq!(rpc.calls("watch_party_leave"), 1);
}

/// `stop()` (sign-out, server switch) does not wait for the rejoin: a party it ended while the
/// request was out stays ended.
#[tokio::test]
async fn a_rejoin_that_returns_after_a_local_stop_changes_nothing() {
    let (rpc, repo) = in_party_a_with_a_rejoin_waiting(StaleRejoin::RegistersANewMember).await;
    repo.stop().await;
    rpc.gate.notify_one();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(party_id(&repo).await, None);
}
