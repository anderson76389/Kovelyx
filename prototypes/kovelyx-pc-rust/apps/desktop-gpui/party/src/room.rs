//! The commands of `party.rs`, for the native pages and player.
use crate::{Happened, Notice, Panel, Preview, State, auth, party, player_host::PlayerHost};
use nuvio_core::{PlayerPlaybackSnapshot, meta::MetaDetails};
use nuvio_party::{PartyMedia, PartyPlayback, PartyStream, PlayerSyncAction};
use nuvio_storage::Database;
use nuvio_sync::Accounts;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, OnceLock, Weak},
};
use tauri::{AppHandle, Host, Manager};
use tokio::{
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    task::AbortHandle,
};

/// Who opens a room, and on which server.
pub struct Account {
    pub accounts: Arc<Accounts>,
    pub backend_url: String,
    pub publishable_key: String,
    /// Not the official one, which an invitation then says.
    pub custom_server: bool,
    /// The profile's own handle, which stops working when it is left.
    pub database: Arc<Database>,
}

/// What the player has open.
#[derive(Clone)]
pub struct Playing {
    pub snapshot: Arc<PlayerPlaybackSnapshot>,
    /// It played before, so waiting is buffering and not the start.
    pub loaded: bool,
    pub media: Option<PartyMedia>,
    /// Only one that may be shared.
    pub stream: Option<PartyStream>,
}

/// Something to show.
pub enum News {
    State(Box<State>),
    Panel(Box<Panel>),
    Happened(Happened),
    Notice(Notice),
    /// The link of an invitation to copy.
    CopyInvite(String),
    /// The player was left for the room's title.
    Watch,
}

/// What the player here does to the room.
enum Told {
    /// The others go along with it. Without a rate, the room's own stays.
    Playback {
        paused: bool,
        position_ms: i64,
        rate: Option<f32>,
    },
    Media(PartyMedia, i64),
    Left {
        media_key: String,
        position_ms: i64,
    },
}

struct Listener(Box<dyn Fn(News) + Send + Sync>);
impl Host for Listener {
    fn details(
        &self,
        _: String,
        _: String,
    ) -> futures::future::BoxFuture<'static, Result<MetaDetails, String>> {
        Box::pin(std::future::ready(Err(String::new())))
    }
    fn event(&self, name: &str, payload: Value) {
        fn read<T: serde::de::DeserializeOwned>(payload: Value) -> Option<T> {
            serde_json::from_value(payload)
                .inspect_err(|error| log::warn!("cannot read what the party says: {error}"))
                .ok()
        }
        let news = match name {
            party::EVENT_PARTY_STATE => read(payload).map(|state| News::State(Box::new(state))),
            party::EVENT_PARTY_EVENT => read(payload).map(News::Happened),
            party::EVENT_PARTY_NOTICE => read(payload).map(News::Notice),
            party::EVENT_PARTY_OVERLAY => match payload["event"].as_str() {
                Some("partyCopyInvite") => {
                    let link = payload["inviteLink"].as_str();
                    link.map(|link| News::CopyInvite(link.to_owned()))
                }
                Some("partyWatch") => Some(News::Watch),
                _ => None,
            },
            _ => None,
        };
        if let Some(news) = news {
            (self.0)(news);
        }
    }
    fn cache_dir(&self) -> Option<PathBuf> {
        None
    }
}

/// `PartyShell` of one open profile. It lets go of the room's connection when it is dropped, and the
/// server then notices that this device is gone.
pub struct Room {
    app: AppHandle,
    tell: UnboundedSender<Told>,
    tasks: Vec<AbortHandle>,
}
impl Drop for Room {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
        self.app.state::<party::PartyShell>().shutdown();
    }
}

fn read<T: serde::de::DeserializeOwned + Default>(value: impl serde::Serialize) -> T {
    let value = serde_json::to_value(value).unwrap_or_default();
    serde_json::from_value(value).unwrap_or_default()
}

impl Room {
    /// `labels` are the texts of the player's panel, by the names `partyControlLabels` gives them.
    /// `news` and `act` are called on background threads.
    pub fn open(
        account: Account,
        news: impl Fn(News) + Send + Sync + 'static,
        act: impl Fn(PlayerSyncAction) + Send + Sync + 'static,
    ) -> Arc<Self> {
        let news = Arc::new(news);
        let told = news.clone();
        let app = AppHandle::new(Arc::new(Listener(Box::new(move |new| told(new)))));
        let opened = auth::Opened {
            server: auth::PartyServerConfig {
                backend_url: account.backend_url,
                publishable_key: account.publishable_key,
                supports_watch_party: true,
                custom: account.custom_server,
            },
            accounts: account.accounts,
            database: account.database,
        };
        let _ = app.state::<auth::Shell>().0.set(opened);
        let panel = move |value| {
            let panel = serde_json::from_value(value).unwrap_or_default();
            news(News::Panel(Box::new(panel)));
        };
        app.state::<PlayerHost>().listen(Arc::new(act), Arc::new(panel));
        let sync = app.clone();
        let mut tasks = tauri::async_runtime::kept(|| party::start_player_sync(sync));
        let (tell, told) = unbounded_channel();
        tasks.push(tokio::spawn(pass_on(app.clone(), told)).abort_handle());
        Arc::new(Self { app, tell, tasks })
    }

    fn shell(&self) -> tauri::State<'_, party::PartyShell> {
        self.app.state()
    }

    /// Asks the server again whether there are parties (`refreshPartyEnabled`).
    pub async fn refresh(&self) {
        let _ = party::party_refresh_enabled(self.app.clone(), self.shell()).await;
    }
    pub async fn set_labels(&self, labels: BTreeMap<String, String>) {
        let _ = party::party_set_controls_labels(self.app.clone(), self.shell(), labels).await;
    }
    pub async fn preview(&self, code: String) -> Preview {
        match party::party_preview(self.app.clone(), self.shell(), code).await {
            Ok(preview) => read(preview),
            Err(_) => Preview {
                error: Some("network".into()),
                ..Default::default()
            },
        }
    }
    /// Why it could not be joined, as the release names it.
    pub async fn join(&self, code: String) -> Result<(), String> {
        let joined = party::party_join(self.app.clone(), self.shell(), code).await;
        joined?.error.map_or(Ok(()), Err)
    }
    pub async fn leave(&self) {
        let _ = party::party_leave(self.app.clone(), self.shell()).await;
    }
    pub async fn end(&self) {
        let _ = party::party_end(self.app.clone(), self.shell()).await;
    }
    pub async fn remove(&self, member: String) {
        let _ = party::party_remove_member(self.app.clone(), self.shell(), member).await;
    }
    pub async fn set_host_only(&self, on: bool) {
        let _ = party::party_set_host_only(self.app.clone(), self.shell(), on).await;
    }
    pub async fn set_sharing(&self, on: bool) {
        let _ = party::party_set_sharing(self.app.clone(), self.shell(), on).await;
    }
    pub async fn say(&self, text: String) {
        let _ = party::party_chat_send(self.app.clone(), self.shell(), text).await;
    }
    pub async fn say_again(&self, key: String) {
        let _ = party::party_chat_retry(self.app.clone(), self.shell(), key).await;
    }
    /// The chat is on screen, so its messages are read.
    pub async fn show_chat(&self, open: bool) {
        let _ = party::party_chat_set_open(self.app.clone(), self.shell(), open).await;
    }
    pub async fn link_companion(&self) {
        let _ = party::party_companion_start(self.app.clone(), self.shell()).await;
    }
    pub async fn unlink_companion(&self) {
        let _ = party::party_companion_leave(self.app.clone(), self.shell()).await;
    }
    /// Where the room is in a title now.
    pub async fn position(&self, media: &PartyMedia) -> Option<i64> {
        let asked = party::party_expected_position(self.shell(), media.key()).await;
        asked.ok().flatten()
    }
    pub fn invite_link(&self, code: &str) -> String {
        party::party_invite_link(self.app.clone(), code.to_owned()).unwrap_or_default()
    }

    /// What plays now. The room looks at it four times a second.
    pub fn playing(&self, playing: Option<Playing>) {
        self.app.state::<PlayerHost>().play(playing);
    }
    /// A control of the player, by the release's name. Returns whether the room takes it: only its
    /// host may use it, or it means something else for who is behind.
    pub fn control(&self, name: &str, value: f64) -> bool {
        party::handle_player_control_block(&self.app, name, value)
    }
    /// Who may control the room paused, went on, went elsewhere or changed the speed
    /// (`publishPartyPlayback`).
    pub fn publish(&self, paused: bool, position_ms: i64, rate: Option<f32>) {
        let _ = self.tell.send(Told::Playback {
            paused,
            position_ms,
            rate,
        });
    }
    /// The host went on to another title, and the room with them.
    pub fn publish_media(&self, media: PartyMedia, position_ms: i64) {
        let _ = self.tell.send(Told::Media(media, position_ms));
    }
    /// The player was left with the room's title in it. It pauses for everybody when nobody else
    /// watches it.
    pub fn left(&self, media_key: String, position_ms: i64) {
        let _ = self.tell.send(Told::Left {
            media_key,
            position_ms,
        });
    }
    /// A button of the player's panel, by the release's name.
    pub fn press(&self, name: &str, on: bool) {
        party::handle_overlay_control(&self.app, name, if on { 1. } else { 0. });
    }
}

/// One after the other, so that the room ends where the player did.
async fn pass_on(app: AppHandle, mut told: UnboundedReceiver<Told>) {
    while let Some(told) = told.recv().await {
        let room = || async {
            let state = party::party_state(app.clone(), app.state()).await.ok()?;
            let playback: Option<PartyPlayback> = state.playback.clone().map(read);
            let state: State = read(state);
            Some((state.party?, playback))
        };
        match told {
            Told::Playback {
                paused,
                position_ms,
                rate,
            } => {
                let rate = match rate {
                    Some(rate) => rate,
                    None => match room().await.and_then(|(_, playback)| playback) {
                        Some(playback) => playback.rate,
                        None => 1.,
                    },
                };
                let shell = app.state();
                let _ = party::party_publish_playback(app.clone(), shell, paused, position_ms, rate).await;
            }
            Told::Media(media, position_ms) => {
                let _ = party::party_publish_media(app.clone(), app.state(), media, position_ms).await;
            }
            Told::Left {
                media_key,
                position_ms,
            } => {
                let Some((party, playback)) = room().await else {
                    continue;
                };
                if let Some(playback) = playback.filter(|playback| !playback.paused)
                    && party.media_key == media_key
                    && !party.others_watch()
                {
                    let (shell, rate) = (app.state(), playback.rate);
                    let _ = party::party_publish_playback(app.clone(), shell, true, position_ms, rate).await;
                }
                let status = "browsing".to_owned();
                let _ = party::party_set_local_status(app.clone(), app.state(), status, None, None).await;
            }
        }
    }
}
