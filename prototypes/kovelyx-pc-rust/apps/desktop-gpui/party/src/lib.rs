//! Watch Party for the native app.
//!
//! The shared `party.rs` owns the room, chat and player synchronization. This adapter is
//! separate because tracking services must not reach the account, and Watch Party has to.
#![allow(dead_code, unused_imports, clippy::all)]
extern crate nuvio_gpui_tracking as tauri;

#[path = "../../shared/src/party.rs"]
mod party;

mod room;
mod view;
pub use nuvio_party::{
    PartyMedia, PartySource, PartyStream, PlayerSyncAction, can_share_stream, is_valid_party_code,
    normalize_party_code,
};
pub use room::{Account, News, Playing, Room};
pub use view::*;

/// The account the room is opened with.
mod auth {
    use nuvio_storage::Database;
    use nuvio_sync::Accounts;
    use std::sync::{Arc, OnceLock};

    #[derive(Clone)]
    pub struct PartyServerConfig {
        pub backend_url: String,
        pub publishable_key: String,
        pub supports_watch_party: bool,
        pub custom: bool,
    }
    pub(crate) struct Opened {
        pub accounts: Arc<Accounts>,
        pub server: PartyServerConfig,
        pub database: Arc<Database>,
    }
    /// Set once: another account or profile opens another room.
    #[derive(Default)]
    pub struct Shell(pub(crate) OnceLock<Opened>);
    pub struct Active(Arc<Database>);
    impl Active {
        pub fn database(&self) -> &Database {
            &self.0
        }
    }
    impl Shell {
        pub fn party_server(&self) -> Result<Option<PartyServerConfig>, String> {
            Ok(self.0.get().map(|opened| opened.server.clone()))
        }
        pub fn accounts(&self) -> Result<Arc<Accounts>, String> {
            let opened = self.0.get().ok_or("no account")?;
            Ok(opened.accounts.clone())
        }
        pub fn active(&self) -> Option<Active> {
            self.0.get().map(|opened| Active(opened.database.clone()))
        }
    }
}

/// The pictures supporters may choose, by their id.
mod membership {
    use std::collections::HashMap;

    #[derive(Default)]
    pub struct MembershipShell;
    impl MembershipShell {
        /// The native app does not list them, so such a picture is not shared.
        pub fn member_avatar_storage_paths(&self) -> HashMap<String, String> {
            HashMap::new()
        }
    }
}

/// What the native player is showing.
mod player_host {
    use nuvio_core::PlayerPlaybackSnapshot;
    use nuvio_party::{PartyMedia, PartyStream, PlayerSyncAction};
    use serde_json::Value;
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
    use tauri::AppHandle;

    type Call<T> = Arc<dyn Fn(T) + Send + Sync>;

    #[derive(Default)]
    pub struct PlayerHost {
        playing: Mutex<Option<crate::Playing>>,
        act: Mutex<Option<Call<PlayerSyncAction>>>,
        panel: Mutex<Option<Call<Value>>>,
        shown: Mutex<Value>,
    }
    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }
    impl PlayerHost {
        pub(crate) fn listen(&self, act: Call<PlayerSyncAction>, panel: Call<Value>) {
            *lock(&self.act) = Some(act);
            *lock(&self.panel) = Some(panel);
        }
        pub(crate) fn play(&self, playing: Option<crate::Playing>) {
            *lock(&self.playing) = playing;
        }
        pub fn current(&self) -> Option<()> {
            lock(&self.playing).as_ref().map(|_| ())
        }
        pub fn party_snapshot(&self) -> Option<(PlayerPlaybackSnapshot, bool)> {
            let playing = lock(&self.playing);
            playing
                .as_ref()
                .map(|playing| ((*playing.snapshot).clone(), playing.loaded))
        }
        pub fn party_current_media(&self) -> Option<PartyMedia> {
            lock(&self.playing).as_ref()?.media.clone()
        }
        pub fn party_current_stream(&self, media_key: &str) -> Option<PartyStream> {
            let mut stream = lock(&self.playing).as_ref()?.stream.clone()?;
            stream.media_key = media_key.to_owned();
            Some(stream)
        }
        pub fn party_apply_sync_action(&self, action: &PlayerSyncAction) {
            let act = lock(&self.act).clone();
            if let Some(act) = act {
                act(action.clone());
            }
        }
        pub fn merge_controls(&self, controls: Value) -> Result<(), String> {
            let panel = controls.get("party").cloned().unwrap_or_default();
            if std::mem::replace(&mut *lock(&self.shown), panel.clone()) != panel
                && let Some(show) = lock(&self.panel).clone()
            {
                show(panel);
            }
            Ok(())
        }
        /// The native player asks the room itself.
        pub fn set_party_synced(&self, _: &AppHandle, _: bool) {}
        /// It leaves when it is told that the room's title is wanted (`partyWatch`).
        pub fn close(&self, _: &AppHandle, _: &str) {}
    }
}
