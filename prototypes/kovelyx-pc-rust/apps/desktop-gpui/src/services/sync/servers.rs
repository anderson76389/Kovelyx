//! The media servers of the account (`ServerSyncService`, `cloud.rs::sync_media_servers`), with the
//! sign-in of each. What is kept, joined and removed is the release's own code; only the exchange
//! is here. A server of a kind that the account refuses stays on this computer.
use super::{Halt, Link, Step};
use nuvio_engines::servers::sync::{
    RefusedServerTypes, ServerSyncSnapshot, SyncedServer, merge_synced_servers, to_sync_payload,
};
use nuvio_sync::AuthError;
use std::{
    collections::{HashMap, HashSet},
    sync::OnceLock,
};

#[derive(Default)]
pub(super) struct Servers {
    pub ready: bool,
    pub changed: bool,
}

fn refused() -> &'static RefusedServerTypes {
    static REFUSED: OnceLock<RefusedServerTypes> = OnceLock::new();
    REFUSED.get_or_init(|| {
        let start = std::time::Instant::now();
        RefusedServerTypes::new(move || start.elapsed().as_millis() as i64)
    })
}

/// A server whose sign-in cannot be read is not in the list, and would be taken from the account.
/// That happens when the store of secrets does not answer, so nothing is exchanged then.
fn here(link: &Link) -> Option<ServerSyncSnapshot> {
    let known = link.data.tracking().server_sync_snapshot()?;
    let saved = link.data.server_records().ok()?;
    (known.servers.len() == saved.len()).then_some(known)
}

async fn upload(link: &Link, snapshot: ServerSyncSnapshot) -> Step {
    let asked = refused().upload(snapshot, |allowed| async move {
        let payload = to_sync_payload(&allowed.servers);
        let push = link.accounts.push_media_servers(allowed.profile_id, &payload);
        // `as_user` keeps another account from getting them.
        link.accounts.as_user(&link.user, push).await
    });
    let sent = match tokio::time::timeout(super::EXCHANGE_LIMIT, asked).await {
        Ok(sent) => sent,
        Err(_) => return Err(Halt::Failed("the request took too long")),
    };
    match sent {
        Ok(sent) => {
            link.data.tracking().server_sync_pushed(&sent);
            Ok(())
        }
        Err(AuthError::Expired) if !link.signed_in().await => Err(Halt::Gone),
        Err(_) => Err(Halt::Failed("the media servers could not be sent")),
    }
}

/// The servers here with what other devices added and removed since the last exchange (`synced`). A
/// server that both have is the one from here, where something was just changed.
fn beside(local: &[SyncedServer], theirs: &[SyncedServer], synced: &HashSet<String>) -> Vec<SyncedServer> {
    let here: HashMap<String, &SyncedServer> = local.iter().map(|server| (server.key(), server)).collect();
    let there: HashSet<String> = theirs.iter().map(SyncedServer::key).collect();
    let kept = theirs.iter().filter_map(|server| {
        let key = server.key();
        match here.get(&key) {
            Some(local) => Some((*local).clone()),
            None => (!synced.contains(&key)).then(|| server.clone()),
        }
    });
    let new = local.iter().filter(|server| {
        let key = server.key();
        !there.contains(&key) && !synced.contains(&key)
    });
    kept.chain(new.cloned()).collect()
}

fn read(theirs: serde_json::Value) -> Step<Vec<SyncedServer>> {
    serde_json::from_value(theirs)
        .map_err(|_| Halt::Failed("the media servers of the account could not be read"))
}

/// This profile has a server, or exchanged one before.
fn has_any(link: &Link) -> Step<bool> {
    let data = &link.data;
    Ok(!data.server_records()?.is_empty() || data.servers_exchanged()?)
}

impl Servers {
    pub async fn first(&mut self, link: &Link) -> Step {
        if !self.ready {
            self.exchange(link).await?;
            self.ready = true;
        }
        Ok(())
    }
    /// What was changed here since.
    pub async fn send(&mut self, link: &Link) -> Step {
        if !self.ready || !has_any(link)? {
            return Ok(());
        }
        match here(link) {
            // The first one, for an account that had none.
            Some(local) if local.synced_keys.is_none() => self.exchange(link).await,
            Some(local) if local.pending_push => self.change(link, local).await,
            _ => Ok(()),
        }
    }

    /// The whole list goes to the account, so it is read first: another device may have added a
    /// server since. Upstream sends its own (`MediaServerSync.kt:83-88`).
    async fn change(&mut self, link: &Link, local: ServerSyncSnapshot) -> Step {
        let theirs = link
            .ask(link.accounts.pull_media_servers(link.data.profile))
            .await?;
        let (Some(theirs), Some(synced)) = (theirs, &local.synced_keys) else {
            return upload(link, local).await;
        };
        let theirs = read(theirs)?;
        let merged = beside(&local.servers, &theirs, synced);
        let same: HashSet<String> = local.servers.iter().map(SyncedServer::key).collect();
        if merged.len() == same.len() && merged.iter().all(|server| same.contains(&server.key())) {
            return upload(link, local).await;
        }
        let keys = theirs.iter().map(SyncedServer::key).collect();
        let tracking = link.data.tracking();
        if !tracking.server_sync_apply(&local, &merged, &keys) {
            return Err(Halt::Failed("the media servers changed during the exchange"));
        }
        tracking.server_sync_pending();
        self.changed = true;
        match here(link) {
            Some(local) => upload(link, local).await,
            None => Ok(()),
        }
    }

    async fn exchange(&mut self, link: &Link) -> Step {
        if has_any(link)?
            && let Some(local) = here(link)
            && local.synced_keys.is_some()
            && local.pending_push
        {
            return self.change(link, local).await;
        }
        let theirs = link
            .ask(link.accounts.pull_media_servers(link.data.profile))
            .await?;
        if theirs.is_none() && !has_any(link)? {
            return Ok(());
        }
        let Some(local) = here(link) else {
            return Ok(());
        };
        let Some(theirs) = theirs else {
            if !local.servers.is_empty() || local.pending_push {
                upload(link, local).await?;
            }
            return Ok(());
        };
        let theirs = read(theirs)?;
        let merged = merge_synced_servers(&local.servers, &theirs, local.synced_keys.as_ref());
        let keys: HashSet<String> = theirs.iter().map(SyncedServer::key).collect();
        let tracking = link.data.tracking();
        if !tracking.server_sync_apply(&local, &merged, &keys) {
            // The list changed meanwhile.
            return Err(Halt::Failed("the media servers changed during the exchange"));
        }
        self.changed |= merged != local.servers;
        let only_here = |server: &SyncedServer| {
            !keys.contains(&server.key()) && !refused().is_refused(&server.provider_id)
        };
        if merged.iter().any(only_here)
            && let Some(local) = here(link)
        {
            upload(link, local).await?;
        }
        Ok(())
    }
}
