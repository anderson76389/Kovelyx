//! What the native app asks of its media servers through the release's own repository
//! (`servers*.rs`): it renews a sign-in when it runs out, remembers which servers do not answer and
//! finds the titles of addons on them. Playing stays with the native app.
use crate::{Profile, host::ApiState, servers_matcher::ServerMatcher};
use nuvio_core::streams::StreamItem;
use nuvio_engines::servers::{
    ServerConnection, ServerError, ServerSession,
    models::{ServerItemDetails, ServerPlaybackEvent, ServerPlaybackSession},
    provider::ServerProvider,
    sync::{ServerSyncSnapshot, SyncedServer},
};
use std::{collections::HashSet, future::Future, sync::Arc};

/// What a command of the servers answers when the profile or its servers changed meanwhile.
pub const SERVER_REQUEST_CANCELLED: &str = crate::servers::CANCELLED_CODE;

/// A server as one of the sources of a title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerSource {
    /// `server:` and the id of its connection.
    pub id: String,
    pub name: String,
    /// It stands before the addons.
    pub preferred: bool,
}

impl Profile {
    /// Runs `ask` with a server the profile is signed in to.
    pub async fn ask_server<T, F, Fut>(&self, id: &str, ask: F) -> Result<T, ServerError>
    where
        F: Fn(Arc<dyn ServerProvider>, ServerSession) -> Fut,
        Fut: Future<Output = Result<T, ServerError>>,
    {
        crate::servers::call(&self.api, id, ask).await
    }

    pub async fn report_server_playback(
        &self,
        started: &ServerSession,
        playback: &ServerPlaybackSession,
        event: ServerPlaybackEvent,
    ) -> Result<(), ServerError> {
        crate::servers::call_for_playback(&self.api, started, |provider, session| async move {
            provider.report(&session, playback, event).await
        })
        .await
    }

    /// The servers that may have a title of an addon, or the one a server's own title is on.
    pub fn server_sources(
        &self,
        kind: &str,
        video: &str,
        season: Option<i32>,
        episode: Option<i32>,
    ) -> Vec<ServerSource> {
        if !has_servers(&self.api) {
            return Vec::new();
        }
        let sources = crate::servers_streams::server_sources(&self.api, kind, video, season, episode);
        let source = |source: crate::servers_streams::ServerSource| ServerSource {
            id: source.addon_id,
            name: source.addon_name,
            preferred: source.preferred,
        };
        sources.into_iter().map(source).collect()
    }
    /// What one of them can play of it. Each result says in `server_target` what it is.
    pub async fn server_streams(
        &self,
        kind: &str,
        video: &str,
        source: &str,
        (season, episode): (Option<i32>, Option<i32>),
        force: bool,
    ) -> Result<Vec<StreamItem>, ServerError> {
        crate::servers_streams::streams_for_addon(&self.api, kind, video, source, season, episode, force)
            .await
    }

    /// Takes over what the server knows of the user's progress, where the profile wants that.
    pub fn import_server_state(&self, title: &ServerItemDetails) {
        let profile = self.api.profile();
        crate::servers_watched::apply_user_state_projection(&self.api, Some(&self.app), profile, title);
    }
    /// The servers of the open profile as the account knows them, and what was exchanged last
    /// (`syncSnapshot`, `applySync`, `markPushed`).
    pub fn server_sync_snapshot(&self) -> Option<ServerSyncSnapshot> {
        crate::servers::server_sync_snapshot(&self.api, self.api.profile())
    }
    /// `keys` are the ones the account has. It is refused when the list changed since `before`.
    pub fn server_sync_apply(
        &self,
        before: &ServerSyncSnapshot,
        servers: &[SyncedServer],
        keys: &HashSet<String>,
    ) -> bool {
        let applied = crate::servers::server_sync_apply(&self.api, before, servers, keys);
        if applied {
            ServerMatcher::shared().clear();
        }
        applied
    }
    /// What was changed here still has to be sent.
    pub fn server_sync_pending(&self) {
        crate::servers::server_sync_mark_pending(&self.api, self.api.profile());
    }
    pub fn server_sync_pushed(&self, sent: &ServerSyncSnapshot) {
        crate::servers::server_sync_mark_pushed(&self.api, sent);
    }
    /// Drops what was found on the servers, for when they changed outside the release's own code.
    pub fn servers_changed(&self) {
        crate::servers::on_profile_changed(&self.api);
        ServerMatcher::shared().clear();
    }
}

/// Reads only what is saved, so a profile without servers never opens their repository.
pub(crate) fn has_servers(api: &ApiState) -> bool {
    !crate::servers::configured_addresses(api).is_empty()
}

/// Marks on media servers (`servers_watched.rs`). Without a server nothing is looked up.
pub(crate) mod marks {
    use crate::api::ApiState;
    pub(crate) use crate::server_marks::{apply, apply_user_state_projection, is_server_item};
    use nuvio_trackers::watched::WatchedItem;
    use std::sync::Arc;

    pub(crate) fn mirror(
        api: &Arc<ApiState>,
        app: Option<&crate::AppHandle>,
        runtime: &tokio::runtime::Handle,
        profile: i32,
        items: &[WatchedItem],
        played: bool,
    ) -> Result<Option<tokio::task::JoinHandle<()>>, String> {
        if !super::has_servers(api) {
            return Ok(None);
        }
        crate::server_marks::mirror(api, app, runtime, profile, items, played)
    }
}
