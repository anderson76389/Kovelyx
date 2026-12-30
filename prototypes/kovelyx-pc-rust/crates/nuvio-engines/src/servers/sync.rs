//! `ServerSync.kt`: account sync payload, merge rules and refused-provider backoff.

use std::collections::{HashMap, HashSet};
use std::error::Error as StdError;
use std::future::Future;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SyncedServer {
    pub id: String,
    pub provider_id: String,
    pub name: String,
    pub address: String,
    pub remote_server_id: String,
    pub remote_user_id: String,
    pub user_name: String,
    pub token: String,
    #[serde(default)]
    pub libraries: Vec<SyncedLibrary>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub use_catalog_metadata: bool,
    pub import_watch_state: Option<bool>,
}

impl std::fmt::Debug for SyncedServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyncedServer")
            .field("id", &self.id)
            .field("provider", &self.provider_id)
            .finish()
    }
}

fn default_true() -> bool {
    true
}

impl SyncedServer {
    pub fn key(&self) -> String {
        server_key(&self.provider_id, &self.remote_server_id, &self.remote_user_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedLibrary {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub selected: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerSyncState {
    #[serde(default)]
    pub pending_push: bool,
    pub synced_keys: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerSyncSnapshot {
    pub profile_id: i32,
    pub version: i64,
    pub servers: Vec<SyncedServer>,
    pub pending_push: bool,
    pub synced_keys: Option<HashSet<String>>,
}

impl crate::servers::models::ServerConnection {
    /// `ServerConnection.toSynced(token)`.
    pub fn to_synced(&self, token: &str) -> SyncedServer {
        SyncedServer {
            id: self.id.clone(),
            provider_id: self.provider_id.clone(),
            name: self.name.clone(),
            address: self.address.clone(),
            remote_server_id: self.remote_server_id.clone(),
            remote_user_id: self.remote_user_id.clone(),
            user_name: self.user_name.clone(),
            token: token.to_string(),
            libraries: self
                .libraries
                .iter()
                .map(|library| SyncedLibrary {
                    id: library.id.clone(),
                    name: library.name.clone(),
                    kind: library.kind.content_type().to_string(),
                    selected: library.selected,
                })
                .collect(),
            enabled: self.enabled,
            use_catalog_metadata: self.use_catalog_metadata,
            import_watch_state: Some(self.import_watch_state),
        }
    }
}

impl SyncedServer {
    /// `SyncedServer.toConnection(id, credentialRef)`.
    pub fn to_connection(&self, id: &str, credential_ref: &str) -> crate::servers::models::ServerConnection {
        use crate::servers::models::{ServerConnection, ServerLibrary, ServerMediaKind};
        ServerConnection {
            id: id.to_string(),
            provider_id: self.provider_id.clone(),
            name: self.name.clone(),
            address: self.address.clone(),
            remote_server_id: self.remote_server_id.clone(),
            remote_user_id: self.remote_user_id.clone(),
            user_name: self.user_name.clone(),
            credential_ref: credential_ref.to_string(),
            libraries: self
                .libraries
                .iter()
                .filter_map(|library| {
                    let kind = match library.kind.as_str() {
                        "movie" => ServerMediaKind::Movie,
                        "series" => ServerMediaKind::Series,
                        "collection" => ServerMediaKind::Collection,
                        "mixed" => ServerMediaKind::Mixed,
                        _ => return None,
                    };
                    Some(ServerLibrary {
                        id: library.id.clone(),
                        name: library.name.clone(),
                        kind,
                        selected: library.selected,
                    })
                })
                .collect(),
            enabled: self.enabled,
            use_catalog_metadata: self.use_catalog_metadata,
            import_watch_state: self.import_watch_state.unwrap_or(false),
        }
    }
}

pub fn server_key(provider_id: &str, remote_server_id: &str, remote_user_id: &str) -> String {
    format!("{provider_id}|{remote_server_id}|{remote_user_id}")
}

pub fn to_sync_payload(servers: &[SyncedServer]) -> serde_json::Value {
    serde_json::to_value(servers).unwrap_or(serde_json::Value::Array(Vec::new()))
}

/// `mergeSyncedServers`: keep local ids where the remote has the same key, preserve local
/// `importWatchState` when the remote omitted it, and keep unsynced local servers on first sync.
pub fn merge_synced_servers(
    local: &[SyncedServer],
    remote: &[SyncedServer],
    synced_keys: Option<&HashSet<String>>,
) -> Vec<SyncedServer> {
    let local_by_key: HashMap<String, &SyncedServer> =
        local.iter().map(|server| (server.key(), server)).collect();
    let remote_keys: HashSet<String> = remote.iter().map(SyncedServer::key).collect();
    let mut merged: Vec<SyncedServer> = remote
        .iter()
        .map(|server| {
            if let Some(local) = local_by_key.get(&server.key()) {
                SyncedServer {
                    id: local.id.clone(),
                    import_watch_state: server.import_watch_state.or(local.import_watch_state),
                    ..server.clone()
                }
            } else {
                server.clone()
            }
        })
        .collect();
    for server in local {
        let key = server.key();
        let unsynced = synced_keys.is_none_or(|keys| !keys.contains(&key));
        if !remote_keys.contains(&key) && unsynced {
            merged.push(server.clone());
        }
    }
    merged
}

/// `RefusedServerTypes`: server providers refused by the backend are left out for a day so
/// the other servers keep syncing; they rejoin automatically when the retry expires.
pub struct RefusedServerTypes {
    refused_at: Mutex<HashMap<String, i64>>,
    now: Box<dyn Fn() -> i64 + Send + Sync>,
}

impl RefusedServerTypes {
    pub fn new(now: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        Self {
            refused_at: Mutex::new(HashMap::new()),
            now: Box::new(now),
        }
    }

    pub fn is_refused(&self, provider_id: &str) -> bool {
        let mut refused = self.refused_at.lock().unwrap_or_else(|e| e.into_inner());
        match refused.get(provider_id).copied() {
            None => false,
            Some(at) if (self.now)() - at < RETRY_AFTER_MS => true,
            Some(_) => {
                refused.remove(provider_id);
                false
            }
        }
    }

    pub async fn upload<F, Fut, E>(
        &self,
        snapshot: ServerSyncSnapshot,
        mut send: F,
    ) -> Result<ServerSyncSnapshot, E>
    where
        F: FnMut(ServerSyncSnapshot) -> Fut,
        Fut: Future<Output = Result<(), E>>,
        E: StdError + Send + Sync + 'static,
    {
        let mut allowed = self.accepted(&snapshot);
        loop {
            match send(allowed.clone()).await {
                Ok(()) => return Ok(allowed),
                Err(error) => {
                    let provider = refused_provider(&error)
                        .filter(|id| allowed.servers.iter().any(|server| server.provider_id == *id))
                        .ok_or(error)?;
                    self.refused_at
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(provider, (self.now)());
                    allowed = self.accepted(&allowed);
                }
            }
        }
    }

    fn accepted(&self, snapshot: &ServerSyncSnapshot) -> ServerSyncSnapshot {
        ServerSyncSnapshot {
            servers: snapshot
                .servers
                .iter()
                .filter(|server| !self.is_refused(&server.provider_id))
                .cloned()
                .collect(),
            ..snapshot.clone()
        }
    }
}

fn refused_provider(error: &(dyn StdError + 'static)) -> Option<String> {
    let mut current: Option<&(dyn StdError + 'static)> = Some(error);
    while let Some(error) = current {
        if let Some(captures) = refused_regex().captures(&error.to_string()) {
            return Some(captures.get(1)?.as_str().to_string());
        }
        current = error.source();
    }
    None
}

fn refused_regex() -> &'static regex::Regex {
    static REGEX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    REGEX.get_or_init(|| {
        regex::Regex::new(r"Unsupported media server provider: ([A-Za-z0-9_-]+)")
            .expect("refused provider regex")
    })
}

const RETRY_AFTER_MS: i64 = 24 * 60 * 60 * 1000;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt;

    #[derive(Debug)]
    struct TestError {
        message: String,
        source: Option<Box<TestError>>,
    }

    impl fmt::Display for TestError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(&self.message)
        }
    }

    impl StdError for TestError {
        fn source(&self) -> Option<&(dyn StdError + 'static)> {
            self.source.as_deref().map(|source| source as _)
        }
    }

    fn synced(id: &str, server: &str, token: &str) -> SyncedServer {
        SyncedServer {
            id: id.to_string(),
            provider_id: "fake".into(),
            name: "Box".into(),
            address: "https://fake.example".into(),
            remote_server_id: server.into(),
            remote_user_id: "user-1".into(),
            user_name: "viewer".into(),
            token: token.into(),
            libraries: vec![SyncedLibrary {
                id: "10".into(),
                name: "Movies".into(),
                kind: "movie".into(),
                selected: true,
            }],
            enabled: true,
            use_catalog_metadata: false,
            import_watch_state: None,
        }
    }

    #[test]
    fn payload_includes_every_field_even_when_default() {
        let payload = to_sync_payload(&[synced("a", "s1", "token-a")]);
        let object = payload.as_array().unwrap()[0].as_object().unwrap();
        let keys: std::collections::BTreeSet<&str> = object.keys().map(String::as_str).collect();
        let expected: std::collections::BTreeSet<&str> = [
            "id",
            "provider_id",
            "name",
            "address",
            "remote_server_id",
            "remote_user_id",
            "user_name",
            "token",
            "libraries",
            "enabled",
            "use_catalog_metadata",
            "import_watch_state",
        ]
        .into_iter()
        .collect();
        assert_eq!(keys, expected);
    }

    #[test]
    fn debug_output_hides_tokens() {
        let server = synced("a", "s1", "secret-token");
        let debug = format!("{server:?}");
        assert_eq!(debug, "SyncedServer { id: \"a\", provider: \"fake\" }");
        assert!(!debug.contains("secret-token"));

        let connection = crate::servers::models::ServerConnection {
            id: "c1".into(),
            provider_id: "fake".into(),
            name: "Box".into(),
            address: "https://fake.example".into(),
            remote_server_id: "s1".into(),
            remote_user_id: "u1".into(),
            user_name: "viewer".into(),
            credential_ref: "cred-1".into(),
            libraries: vec![],
            enabled: true,
            use_catalog_metadata: false,
            import_watch_state: false,
        };
        let session = crate::servers::models::ServerSession {
            connection: connection.clone(),
            token: "secret-token".into(),
        };
        assert_eq!(format!("{session:?}"), "ServerSession(connection=c1)");
        let sign_in = crate::servers::models::ServerSignIn {
            address: "https://fake.example".into(),
            server_name: "Box".into(),
            server_id: "s1".into(),
            user_id: "u1".into(),
            user_name: "viewer".into(),
            token: "secret-token".into(),
        };
        assert_eq!(format!("{sign_in:?}"), "ServerSignIn(serverId=s1)");
        assert!(!format!("{connection:?}").contains("secret-token"));

        let playback = crate::servers::models::ServerPlaybackSession {
            target: crate::servers::models::ServerPlaybackTarget {
                item: crate::servers::models::ServerItemRef {
                    connection_id: "c1".into(),
                    item_id: "42".into(),
                },
                media_source_id: None,
            },
            media_source_id: "ms".into(),
            url: "https://fake.example/stream?token=secret-token".into(),
            headers: [("X-Plex-Token".into(), "secret-token".into())]
                .into_iter()
                .collect(),
            subtitles: vec![],
            play_session_id: None,
            play_method: crate::servers::models::ServerPlayMethod::DirectPlay,
            audio_tracks: vec![],
            burn_in_subtitles: vec![],
            transcode_reasons: vec![],
        };
        assert_eq!(
            format!("{playback:?}"),
            "ServerPlaybackSession(item=42, method=DirectPlay)"
        );
        assert!(!format!("{playback:?}").contains("secret-token"));
    }

    #[test]
    fn converts_connections_with_mixed_libraries_both_ways() {
        use crate::servers::models::{ServerConnection, ServerLibrary, ServerMediaKind};
        let connection = ServerConnection {
            id: "c1".into(),
            provider_id: "fake".into(),
            name: "Box".into(),
            address: "https://fake.example".into(),
            remote_server_id: "s1".into(),
            remote_user_id: "u1".into(),
            user_name: "viewer".into(),
            credential_ref: "k1".into(),
            libraries: vec![ServerLibrary {
                id: "90".into(),
                name: "Everything".into(),
                kind: ServerMediaKind::Mixed,
                selected: false,
            }],
            enabled: false,
            use_catalog_metadata: true,
            import_watch_state: true,
        };
        let synced = connection.to_synced("token-1");
        assert_eq!(
            synced.libraries,
            vec![SyncedLibrary {
                id: "90".into(),
                name: "Everything".into(),
                kind: "mixed".into(),
                selected: false,
            }]
        );
        assert_eq!(synced.import_watch_state, Some(true));
        let restored = synced.to_connection("local-id", "cred-ref");
        assert_eq!(restored.id, "local-id");
        assert_eq!(restored.credential_ref, "cred-ref");
        assert_eq!(restored.libraries, connection.libraries);
        assert!(!restored.enabled);
        assert!(restored.use_catalog_metadata);
        assert!(restored.import_watch_state);
        assert_eq!(connection.selected_libraries().len(), 0);
        let mut selected = connection;
        selected.libraries[0].selected = true;
        assert_eq!(selected.selected_libraries_for(ServerMediaKind::Movie).len(), 1);
        assert_eq!(
            selected.selected_libraries_for(ServerMediaKind::Collection).len(),
            0
        );
    }

    #[test]
    fn first_merge_keeps_local_ids_and_unsynced_local_servers() {
        let merged = merge_synced_servers(
            &[synced("local-a", "s1", "old"), synced("local-c", "s3", "token-c")],
            &[
                synced("remote-a", "s1", "new"),
                synced("remote-b", "s2", "token-b"),
            ],
            None,
        );
        let ids: Vec<&str> = merged.iter().map(|server| server.id.as_str()).collect();
        assert_eq!(ids, vec!["local-a", "remote-b", "local-c"]);
        assert_eq!(merged[0].token, "new");
    }

    #[test]
    fn keeps_local_import_setting_when_remote_has_none() {
        let mut local = synced("local-a", "s1", "token-a");
        local.import_watch_state = Some(true);
        let mut remote_b = synced("remote-b", "s2", "token-b");
        remote_b.import_watch_state = Some(false);
        let merged = merge_synced_servers(&[local], &[synced("remote-a", "s1", "token-a"), remote_b], None);
        assert_eq!(
            merged
                .iter()
                .map(|server| server.import_watch_state)
                .collect::<Vec<_>>(),
            vec![Some(true), Some(false)]
        );
    }

    #[test]
    fn later_merges_drop_servers_removed_elsewhere() {
        let local = vec![
            synced("a", "s1", "token-a"),
            synced("b", "s2", "token-b"),
            synced("c", "s3", "token-c"),
        ];
        let synced_keys: HashSet<String> = [
            server_key("fake", "s1", "user-1"),
            server_key("fake", "s2", "user-1"),
        ]
        .into_iter()
        .collect();
        let merged = merge_synced_servers(&local, &[synced("a", "s1", "token-a")], Some(&synced_keys));
        let ids: Vec<&str> = merged.iter().map(|server| server.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "c"]);
    }

    #[test]
    fn refuses_a_provider_and_retries_after_a_day() {
        let clock = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(1_000));
        let refused = RefusedServerTypes::new({
            let clock = clock.clone();
            move || clock.load(std::sync::atomic::Ordering::SeqCst)
        });
        let snapshot = ServerSyncSnapshot {
            profile_id: 2,
            version: 7,
            servers: vec![
                synced("a", "s1", "token-a"),
                SyncedServer {
                    provider_id: "plex".into(),
                    ..synced("b", "s2", "token-b")
                },
            ],
            pending_push: true,
            synced_keys: None,
        };
        let mut sent: Vec<Vec<String>> = Vec::new();
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let uploaded = runtime
            .block_on(refused.upload(snapshot.clone(), |upload| {
                sent.push(
                    upload
                        .servers
                        .iter()
                        .map(|server| server.provider_id.clone())
                        .collect(),
                );
                let fail = upload
                    .servers
                    .iter()
                    .find(|server| server.provider_id == "plex")
                    .is_some();
                async move {
                    if fail {
                        Err(TestError {
                            message: "Unsupported media server provider: plex\nURL: x".into(),
                            source: None,
                        })
                    } else {
                        Ok(())
                    }
                }
            }))
            .unwrap();
        assert_eq!(sent[0], vec!["fake", "plex"]);
        assert_eq!(sent[1], vec!["fake"]);
        assert_eq!(uploaded.servers.len(), 1);
        assert!(refused.is_refused("plex"));

        clock.fetch_add(23 * 3_600_000, std::sync::atomic::Ordering::SeqCst);
        sent.clear();
        runtime
            .block_on(refused.upload(snapshot.clone(), |upload| {
                sent.push(
                    upload
                        .servers
                        .iter()
                        .map(|server| server.provider_id.clone())
                        .collect(),
                );
                async { Ok::<(), TestError>(()) }
            }))
            .unwrap();
        assert_eq!(sent, vec![vec!["fake"]]);

        clock.fetch_add(2 * 3_600_000, std::sync::atomic::Ordering::SeqCst);
        assert!(!refused.is_refused("plex"));
        sent.clear();
        runtime
            .block_on(refused.upload(snapshot, |upload| {
                sent.push(
                    upload
                        .servers
                        .iter()
                        .map(|server| server.provider_id.clone())
                        .collect(),
                );
                async { Ok::<(), TestError>(()) }
            }))
            .unwrap();
        assert_eq!(sent, vec![vec!["fake", "plex"]]);
    }

    #[tokio::test]
    async fn finds_refused_provider_in_a_cause_and_ignores_unrelated_failures() {
        let clock = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(1_000));
        let refused = RefusedServerTypes::new({
            let clock = clock.clone();
            move || clock.load(std::sync::atomic::Ordering::SeqCst)
        });
        let snapshot = ServerSyncSnapshot {
            profile_id: 1,
            version: 1,
            servers: vec![synced("a", "s1", "token-a")],
            pending_push: true,
            synced_keys: None,
        };
        let error = TestError {
            message: "Request failed".into(),
            source: Some(Box::new(TestError {
                message: "Unsupported media server provider: plex".into(),
                source: None,
            })),
        };
        let result = refused
            .upload(snapshot.clone(), |_| {
                let message = error.to_string();
                async move {
                    Err::<(), TestError>(TestError {
                        message,
                        source: None,
                    })
                }
            })
            .await;
        assert!(result.is_err());
        assert!(!refused.is_refused("plex"));

        let inner = TestError {
            message: "Unsupported media server provider: fake".into(),
            source: None,
        };
        let upload = refused
            .upload(snapshot.clone(), |upload| {
                let refused_fake = upload.servers.iter().any(|server| server.provider_id == "fake");
                let inner = TestError {
                    message: inner.message.clone(),
                    source: None,
                };
                async move {
                    if refused_fake {
                        Err::<(), TestError>(TestError {
                            message: "Request failed".into(),
                            source: Some(Box::new(inner)),
                        })
                    } else {
                        Ok(())
                    }
                }
            })
            .await;
        // A refusal naming a type in the list is swallowed; the retry has no servers and succeeds.
        assert!(upload.is_ok());
        assert!(refused.is_refused("fake"));
    }
}
