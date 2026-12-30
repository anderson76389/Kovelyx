//! `ServerProvider.kt`: media-server provider contract and capability flags.

use futures::future::BoxFuture;

use super::models::{
    ServerCandidate, ServerCapability, ServerDownload, ServerEpisode, ServerError, ServerFailure,
    ServerIndexEntry, ServerItemDetails, ServerLibrary, ServerMediaKind, ServerPage, ServerPlaybackEvent,
    ServerPlaybackRequest, ServerPlaybackSession, ServerPlaybackTarget, ServerSession, ServerSignIn,
    ServerTitle, ServerTitleQuery,
};

fn unsupported<'a, T: Send + 'a>() -> BoxFuture<'a, Result<T, ServerError>> {
    Box::pin(async { Err(ServerError::Failure(ServerFailure::Unsupported)) })
}

/// `ServerProvider` (the async methods return boxed futures so the trait stays object-safe
/// without adding an async-trait dependency).
pub trait ServerProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    fn capabilities(&self) -> &'static [ServerCapability];
    fn minimum_version(&self) -> &'static str;

    fn supports(&self, capability: ServerCapability) -> bool {
        self.capabilities().contains(&capability)
    }

    fn sign_in<'a>(
        &'a self,
        address: &'a str,
        username: &'a str,
        password: &'a str,
    ) -> BoxFuture<'a, Result<ServerSignIn, ServerError>> {
        let _ = (address, username, password);
        unsupported()
    }

    fn libraries<'a>(
        &'a self,
        session: &'a ServerSession,
    ) -> BoxFuture<'a, Result<Vec<ServerLibrary>, ServerError>> {
        let _ = session;
        unsupported()
    }

    fn library_page<'a>(
        &'a self,
        session: &'a ServerSession,
        library: &'a ServerLibrary,
        start: usize,
        limit: usize,
    ) -> BoxFuture<'a, Result<ServerPage<ServerTitle>, ServerError>> {
        let _ = (session, library, start, limit);
        unsupported()
    }

    fn details<'a>(
        &'a self,
        session: &'a ServerSession,
        item_id: &'a str,
    ) -> BoxFuture<'a, Result<ServerItemDetails, ServerError>> {
        let _ = (session, item_id);
        unsupported()
    }

    fn candidates<'a>(
        &'a self,
        session: &'a ServerSession,
        item_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ServerCandidate>, ServerError>> {
        let _ = (session, item_id);
        unsupported()
    }

    fn prepare_playback<'a>(
        &'a self,
        session: &'a ServerSession,
        request: ServerPlaybackRequest,
    ) -> BoxFuture<'a, Result<ServerPlaybackSession, ServerError>> {
        let _ = (session, request);
        unsupported()
    }

    fn download<'a>(
        &'a self,
        session: &'a ServerSession,
        target: ServerPlaybackTarget,
    ) -> BoxFuture<'a, Result<ServerDownload, ServerError>> {
        let _ = (session, target);
        unsupported()
    }

    fn report<'a>(
        &'a self,
        session: &'a ServerSession,
        playback: &'a ServerPlaybackSession,
        event: ServerPlaybackEvent,
    ) -> BoxFuture<'a, Result<(), ServerError>> {
        let _ = (session, playback, event);
        Box::pin(async { Ok(()) })
    }

    fn sign_out<'a>(&'a self, session: &'a ServerSession) -> BoxFuture<'a, Result<(), ServerError>> {
        let _ = session;
        Box::pin(async { Ok(()) })
    }

    fn renewal_due(&self, session: &ServerSession) -> bool {
        let _ = session;
        false
    }

    fn renew_token<'a>(
        &'a self,
        session: &'a ServerSession,
        failure: Option<&'a ServerError>,
    ) -> BoxFuture<'a, Result<Option<String>, ServerError>> {
        let _ = (session, failure);
        Box::pin(async { Ok(None) })
    }

    fn token_for_account(&self, token: &str) -> String {
        token.to_string()
    }

    fn keeps_local_token(&self, local: &str, from_account: &str) -> bool {
        let _ = (local, from_account);
        false
    }

    fn renewal_changes_account(&self, previous: &str, renewed: &str) -> bool {
        let _ = (previous, renewed);
        true
    }

    fn collection_page<'a>(
        &'a self,
        session: &'a ServerSession,
        collection_id: &'a str,
        start: usize,
        limit: usize,
    ) -> BoxFuture<'a, Result<ServerPage<ServerTitle>, ServerError>> {
        let _ = (session, collection_id, start, limit);
        unsupported()
    }

    fn search<'a>(
        &'a self,
        session: &'a ServerSession,
        kind: ServerMediaKind,
        libraries: &'a [ServerLibrary],
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<ServerTitle>, ServerError>> {
        let _ = (session, kind, libraries, query, limit);
        unsupported()
    }

    fn resume_items<'a>(
        &'a self,
        session: &'a ServerSession,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<ServerTitle>, ServerError>> {
        let _ = (session, limit);
        unsupported()
    }

    fn set_played<'a>(
        &'a self,
        session: &'a ServerSession,
        item_id: &'a str,
        played: bool,
    ) -> BoxFuture<'a, Result<(), ServerError>> {
        let _ = (session, item_id, played);
        unsupported()
    }

    fn external_id_index<'a>(
        &'a self,
        session: &'a ServerSession,
        library: &'a ServerLibrary,
        start: usize,
        limit: usize,
    ) -> BoxFuture<'a, Result<ServerPage<ServerIndexEntry>, ServerError>> {
        let _ = (session, library, start, limit);
        unsupported()
    }

    fn lookup_title<'a>(
        &'a self,
        session: &'a ServerSession,
        library: &'a ServerLibrary,
        query: ServerTitleQuery,
    ) -> BoxFuture<'a, Result<Option<Vec<ServerIndexEntry>>, ServerError>> {
        let _ = (session, library, query);
        Box::pin(async { Ok(None) })
    }

    fn find_episode<'a>(
        &'a self,
        session: &'a ServerSession,
        series_item_id: &'a str,
        season: i32,
        episode: i32,
    ) -> BoxFuture<'a, Result<Option<ServerEpisode>, ServerError>> {
        let _ = (session, series_item_id, season, episode);
        unsupported()
    }
}
