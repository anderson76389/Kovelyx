//! Watch Party (`party.svelte.ts`): the room of the open profile, what the player tells it and what
//! it asks of the player. The room itself is the release's (`nuvio-gpui-party`).
use super::*;
use crate::locale_format::{Arg, text};
use crate::player::Command;
use gpui::{App, ClipboardItem, FocusHandle};
use nuvio_gpui_party::{
    Account, News, PartyMedia, PartySource, PartyStream, PlayerSyncAction, Playing, Room, State,
    can_share_stream,
};
use nuvio_trackers::WatchProgressPlaybackSession;
use std::collections::BTreeMap;

mod chat;
mod face;
mod in_player;
mod lobby;
use chat::{Look, chat};
pub(super) use lobby::{overlay, render};

/// `PARTY_DESCRIPTION_LIMIT`.
const DESCRIPTION: usize = nuvio_party::PARTY_DESCRIPTION_LIMIT;

/// `partyControlLabels`: the texts of the player's panel, which the room fills in.
const LABELS: &[(&str, &str)] = &[
    ("title", "party_title"),
    ("reconnecting", "party_reconnecting"),
    ("hostOnlyNote", "party_host_only_note"),
    ("unavailable", "party_unavailable"),
    ("signInRequired", "party_sign_in_required"),
    ("errorNotFound", "party_error_not_found"),
    ("errorFull", "party_error_full"),
    ("errorRemoved", "party_error_removed"),
    ("errorEnded", "party_error_ended"),
    ("errorRateLimited", "party_error_rate_limited"),
    ("errorNetwork", "party_error_network"),
    ("memberJoined", "party_member_joined"),
    ("memberLeft", "party_member_left"),
    ("removed", "party_removed"),
    ("ended", "party_ended"),
    ("mediaChanged", "party_media_changed"),
    ("controlHostOnly", "party_control_host_only"),
    ("controlEveryone", "party_control_everyone"),
    ("caughtUp", "party_caught_up"),
    ("actionPaused", "party_action_paused"),
    ("actionResumed", "party_action_resumed"),
    ("actionSeeked", "party_action_seeked"),
    ("actionSpeed", "party_action_speed"),
    ("statusReady", "party_status_ready"),
    ("statusBuffering", "party_status_buffering"),
    ("statusLoading", "party_status_loading"),
    ("statusChoosing", "party_status_choosing"),
    ("statusElsewhere", "party_status_elsewhere"),
    ("statusOffline", "party_status_offline"),
    ("behind", "party_behind"),
    ("behindTitle", "party_behind_title"),
    ("waiting", "party_waiting"),
    ("waitingFor", "party_waiting_for"),
    ("pausedForYou", "party_paused_for_you"),
    ("nowWatching", "party_now_watching"),
    ("switch", "party_switch"),
    ("switchMessage", "party_switch_message"),
    ("shareUnavailable", "party_share_unavailable"),
    ("seats", "party_seats"),
    ("removeTitle", "party_remove_title"),
    ("episodeFormat", "party_episode_format"),
    ("you", "party_you"),
];

/// `PendingSeekWindow`: how long the player may take to be where it was sent.
const SETTLES: Duration = Duration::from_millis(1_500);
/// How often the player is asked whether another title follows the one it let go of.
const FOLLOWS: Duration = Duration::from_millis(250);

/// How long the button of an invitation shows that it was copied.
const COPIED: Duration = Duration::from_millis(1_800);

/// What a question on the page or in the player is about.
#[derive(Clone, PartialEq)]
pub(crate) enum Ask {
    Remove {
        id: String,
        name: String,
    },
    End,
    /// Everybody goes on with what plays here.
    Switch,
}

/// What the room is told of the title that plays.
#[derive(Clone)]
pub(crate) struct Title {
    media: PartyMedia,
    stream: Option<PartyStream>,
}

#[derive(Default)]
pub(crate) struct Ui {
    room: Option<Arc<Room>>,
    news: Option<gpui::Task<()>>,
    /// It said what there is.
    heard: bool,
    pub(crate) state: State,
    pub(crate) panel: nuvio_gpui_party::Panel,
    title: Option<Title>,
    /// The title before it, while the player goes from one to the other.
    before: Option<String>,
    /// Where the user went and whether they paused, before the player says so itself.
    sought: Option<(i64, Instant)>,
    paused: Option<(bool, Instant)>,
    loaded: bool,
    lobby: lobby::Lobby,
    pub(crate) chat: chat::Scroll,
    /// The player's panel shows the chat.
    pub(crate) panel_chat: bool,
    /// The room knows that its chat is on screen.
    chat_told: bool,
    copied: Option<Instant>,
    pub(crate) ask: Option<(Ask, FocusHandle)>,
}

impl Ui {
    /// A room, or joining one, comes before a prompt to go on with a title.
    pub(super) fn blocks_resume_launch(&self) -> bool {
        self.state.party.is_some() || self.state.busy
    }
    /// The page is left.
    pub(super) fn leave_page(&mut self) {
        self.ask = None;
        if std::mem::take(&mut self.lobby).linking
            && let Some(room) = self.room.clone()
        {
            rt().spawn(async move { room.unlink_companion().await });
        }
    }
    pub(super) fn is_shared(&self, row: &StreamItem) -> bool {
        let stream = self.state.shared_stream.as_ref();
        stream.is_some_and(|stream| row.url.as_ref() == Some(&stream.url))
    }
    pub(crate) fn just_copied(&self) -> bool {
        self.copied.is_some_and(|at| at.elapsed() < COPIED)
    }
}

/// `partySharedStream`: the host's stream for this title, and what it is called.
pub(super) fn shared(a: &Desktop, meta: &MetaDetails, video: &str, cx: &App) -> Option<(StreamItem, String)> {
    let state = &a.party.state;
    let (party, stream) = (state.party.as_ref()?, state.shared_stream.as_ref()?);
    let episode = meta.videos.iter().find(|episode| episode.id == video);
    let (season, number) = (episode.and_then(|e| e.season), episode.and_then(|e| e.episode));
    let here = nuvio_party::party_media_key(&meta.kind, &meta.id, season, number);
    if stream.media_key != party.media_key || here != party.media_key {
        return None;
    }
    let label = match party.host() {
        Some(host) => said(cx, "party_shared_by", &[&host.display_name]),
        None => crate::locale::tr(cx, "party_source", "Party source").to_owned(),
    };
    let mut item = stream.to_stream_item();
    if item.name.as_ref().is_none_or(|name| name.trim().is_empty()) {
        item.name = stream
            .filename
            .clone()
            .or_else(|| Some(crate::locale::tr(cx, "party_source", "Party source").to_owned()));
    }
    Some((item, label))
}

/// A text of the party with its names and times in it.
fn said(cx: &App, key: &'static str, parts: &[&str]) -> String {
    let parts: Vec<Arg> = parts.iter().map(|part| Arg::Text(part)).collect();
    text(cx, key, "", &parts)
}

/// `partyMediaEpisodeLabel`.
fn episode_label(media: &PartyMedia, cx: &App) -> Option<String> {
    let (season, episode) = (media.season?, media.episode?);
    let numbers = [Arg::Number(season), Arg::Number(episode)];
    let label = text(cx, "party_episode_format", "S%1$d E%2$d", &numbers);
    let title = media.episode_title.as_deref().map(str::trim);
    match title.filter(|title| !title.is_empty()) {
        Some(title) => Some(format!("{label} · {title}")),
        None => Some(label),
    }
}
/// `partyMediaDisplayTitle`.
fn display_title(media: &PartyMedia, cx: &App) -> String {
    let unnamed = PartyMedia {
        episode_title: None,
        ..media.clone()
    };
    match episode_label(&unnamed, cx) {
        None => media.title.clone(),
        Some(label) if media.title.trim().is_empty() => label,
        Some(label) => format!("{} · {label}", media.title),
    }
}

/// `formatPlaybackTime`.
fn clock(ms: i64) -> String {
    let seconds = ms.max(0) / 1_000;
    let (hours, minutes, seconds) = (seconds / 3_600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// `partyErrorMessage`.
fn error_text(code: &str, cx: &App) -> &'static str {
    let (key, english) = match code {
        "party_not_found" => ("party_error_not_found", "No party with this code"),
        "party_full" => ("party_error_full", "This party is full"),
        "removed" | "not_member" => ("party_error_removed", "You were removed from this party"),
        "party_ended" => ("party_error_ended", "This party has ended"),
        "rate_limited" => ("party_error_rate_limited", "Too many attempts. Try again later"),
        "sign_in_required" | "profile_required" => ("party_sign_in_required", "Sign in to use Watch Party"),
        "unavailable" | "party_active" => ("party_unavailable", "Watch Party is not available"),
        _ => ("party_error_network", "Something went wrong. Try again"),
    };
    crate::locale::tr(cx, key, english)
}

/// `currentPartyMedia` and `currentPartyStream`: what plays, as the others may see it.
pub(super) fn title(
    session: &WatchProgressPlaybackSession,
    row: Option<&StreamItem>,
    url: &str,
    headers: &[String],
) -> Title {
    let text = |value: &Option<String>| value.clone().filter(|value| !value.trim().is_empty());
    let hints = row.map(|row| &row.behavior_hints);
    let torrent = row.filter(|row| services::network_source(row).is_some() && row.info_hash.is_some());
    let source = PartySource {
        info_hash: torrent.and_then(|row| row.info_hash.clone()),
        file_idx: torrent.and_then(|row| row.file_idx),
        filename: hints.and_then(|hints| hints.filename.clone()),
        video_size: None,
        binge_group: hints.and_then(|hints| hints.binge_group.clone()),
        addon_id: session
            .provider_addon_id
            .clone()
            .or_else(|| row.map(|row| row.addon_id.clone())),
        name: session
            .last_stream_title
            .clone()
            .or_else(|| row.and_then(|row| row.name.clone())),
    };
    let kind = match session.content_type.trim() {
        "" => session.parent_meta_type.clone(),
        kind => kind.to_owned(),
    };
    let description = text(&session.pause_description);
    let media = PartyMedia {
        kind,
        meta_id: session.parent_meta_id.clone(),
        meta_type: session.parent_meta_type.clone(),
        video_id: text(&Some(session.video_id.clone())),
        season: session.season_number,
        episode: session.episode_number,
        title: session.title.clone(),
        episode_title: session.episode_title.clone(),
        description: description.map(|text| text.chars().take(DESCRIPTION).collect()),
        poster: session.poster.clone(),
        background: session.background.clone(),
        logo: session.logo.clone(),
        source: Some(source),
    };
    let stream = row
        .filter(|row| can_share_stream(url, row.server_target.is_some()))
        .map(|row| PartyStream {
            media_key: media.key(),
            url: url.to_owned(),
            headers: headers
                .iter()
                .filter_map(|line| line.split_once(':'))
                .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
                .collect(),
            response_headers: BTreeMap::new(),
            name: row.name.clone().or_else(|| row.title.clone()),
            description: row.description.clone(),
            addon_name: row.addon_name.clone(),
            addon_id: row.addon_id.clone(),
            addon_logo: row.addon_logo.clone(),
            filename: row.behavior_hints.filename.clone(),
            video_size: row.behavior_hints.video_size,
            binge_group: row.behavior_hints.binge_group.clone(),
            stream_type: row.stream_type.clone(),
            badges: row.badges.clone(),
            clear_keys: row.behavior_hints.clear_keys.clone(),
        });
    Title { media, stream }
}

/// The title of the room where no addon knows it.
fn bare(media: &PartyMedia) -> MetaDetails {
    MetaDetails {
        id: media.meta_id.clone(),
        kind: media.meta_type.clone(),
        name: media.title.clone(),
        poster: media.poster.clone(),
        logo: media.logo.clone(),
        background: media.background.clone(),
        ..Default::default()
    }
}
/// The episode of the room in a title, which is added when it is not listed there.
fn placed(mut meta: MetaDetails, media: &PartyMedia) -> (MetaDetails, String) {
    let id = media.video_id.clone().filter(|id| !id.trim().is_empty());
    if media.season.is_none() && media.episode.is_none() {
        let own = meta.default_video_id.clone();
        let video = id.or(own).unwrap_or_else(|| meta.id.clone());
        return (meta, video);
    }
    let known = |video: &&nuvio_core::meta::MetaVideo| Some(&video.id) == id.as_ref();
    let same =
        |video: &&nuvio_core::meta::MetaVideo| video.season == media.season && video.episode == media.episode;
    let listed = meta.videos.iter().find(known);
    if let Some(video) = listed.or_else(|| meta.videos.iter().find(same)) {
        let video = video.id.clone();
        return (meta, video);
    }
    let id = id.unwrap_or_else(|| meta.id.clone());
    meta.videos.push(nuvio_core::meta::MetaVideo {
        id: id.clone(),
        title: media.episode_title.clone().unwrap_or_default(),
        season: media.season,
        episode: media.episode,
        available: true,
        ..Default::default()
    });
    (meta, id)
}

/// What a control comes to, as the others are told it: a state and a place instead of a change.
fn meant(command: Command, paused: bool, at: i64, duration: i64) -> Command {
    let within = |to: i64| match duration {
        ..=0 => to.max(0),
        _ => to.clamp(0, duration),
    };
    match command {
        Command::Toggle => Command::SetPaused(!paused),
        Command::SeekBy(by) => Command::SeekTo(within(at + by)),
        Command::SeekTo(to) => Command::SeekTo(within(to)),
        command => command,
    }
}

enum Heard {
    News(News),
    Do(PlayerSyncAction),
}

impl Player {
    /// `startParty`: the profile is open. Only an account has parties.
    pub(super) fn begin_party(&mut self, cx: &mut Context<Self>) {
        self.reset_party();
        let Some(accounts) = self.cloud() else { return };
        let a = self.app();
        let Some(data) = a.data.as_ref() else { return };
        let Some((backend_url, publishable_key)) = accounts.watch_party_endpoint() else {
            return;
        };
        let official = option_env!("SUPABASE_URL").map(|url| url.trim_end_matches('/'));
        let account = Account {
            custom_server: official != Some(backend_url.trim_end_matches('/')),
            backend_url: backend_url.to_owned(),
            publishable_key: publishable_key.to_owned(),
            accounts,
            database: data.db.clone(),
        };
        let (tell, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let act = tell.clone();
        let room = {
            let _runtime = rt().enter();
            Room::open(
                account,
                move |news| drop(tell.send(Heard::News(news))),
                move |action| drop(act.send(Heard::Do(action))),
            )
        };
        let labels = party_labels(cx);
        let asked = room.clone();
        rt().spawn(async move {
            asked.set_labels(labels).await;
            asked.refresh().await;
        });
        let news = cx.spawn(async move |this, cx| {
            while let Some(heard) = heard.recv().await {
                let told = this.update(cx, |v, cx| match heard {
                    Heard::News(news) => v.party_news(news, cx),
                    Heard::Do(action) => v.follow_party(action, cx),
                });
                if told.is_err() {
                    break;
                }
            }
        });
        let party = &mut self.app().party;
        party.room = Some(room);
        party.news = Some(news);
    }

    /// The window is used again (`refreshPartyOnForeground`).
    pub(crate) fn refresh_party(&mut self) {
        if let Some(room) = self.party_room() {
            rt().spawn(async move { room.refresh().await });
        }
    }

    pub(crate) fn party_room(&self) -> Option<Arc<Room>> {
        self.desktop.as_ref()?.party.room.clone()
    }

    pub(crate) fn reset_party(&mut self) {
        if let Some(a) = self.desktop.as_mut() {
            a.party = Ui::default();
            a.fields.party_code.clear();
            a.fields.party_message.clear();
            a.fields.playback_party_message.clear();
        }
    }

    fn party_news(&mut self, news: News, cx: &mut Context<Self>) {
        match news {
            News::State(state) => {
                let party = &mut self.app().party;
                if std::mem::replace(&mut party.heard, true) && party.state == *state {
                    return;
                }
                party.chat.follow(&party.state.chat, &state.chat);
                let gone = party.state.party.is_some() && state.party.is_none();
                let title = |state: &State| {
                    state
                        .party
                        .as_ref()
                        .map(|room| (room.id.clone(), room.media_key.clone()))
                };
                let (was, now) = (title(&party.state), title(&state));
                let moved = was
                    .zip(now)
                    .is_some_and(|(was, now)| was.0 == now.0 && was.1 != now.1);
                party.state = *state;
                if moved {
                    self.follow_party_title(cx);
                }
                let party = &mut self.app().party;
                if gone {
                    party.ask = None;
                    self.app().fields.party_message.clear();
                    self.app().fields.playback_party_message.clear();
                }
                self.follow_lobby(cx);
            }
            News::Panel(panel) => {
                let party = &mut self.app().party;
                if party.panel == *panel {
                    return;
                }
                let said = panel.message_token != party.panel.message_token;
                let message = panel.message.clone();
                party.panel = *panel;
                if said && !message.is_empty() && self.commands.is_some() {
                    self.toast(message, None, cx);
                }
            }
            News::Happened(what) => {
                let name = what.member_name.as_deref().unwrap_or_default();
                let title = what.media_title.as_deref().unwrap_or_default();
                let message = match what.kind.as_str() {
                    "member_joined" => said(cx, "party_member_joined", &[name]),
                    "member_left" => said(cx, "party_member_left", &[name]),
                    "removed" => said(cx, "party_removed", &[]),
                    "ended" => said(cx, "party_ended", &[]),
                    "media_changed" => said(cx, "party_media_changed", &[title]),
                    "control_changed" if what.host_only == Some(true) => {
                        said(cx, "party_control_host_only", &[])
                    }
                    "control_changed" => said(cx, "party_control_everyone", &[]),
                    _ => return,
                };
                self.party_toast(message);
            }
            News::Notice(notice) => {
                let name = notice.name.as_str();
                let message = match notice.action.as_str() {
                    "paused" => said(cx, "party_action_paused", &[name]),
                    "resumed" => said(cx, "party_action_resumed", &[name]),
                    "seeked" => said(cx, "party_action_seeked", &[name, &clock(notice.position_ms)]),
                    "speed" => said(cx, "party_action_speed", &[name, &format!("{}x", notice.rate)]),
                    _ => return,
                };
                self.party_toast(message);
            }
            News::CopyInvite(link) => self.copy_invite(link, cx),
            News::Watch => {
                self.stop(cx);
                self.restore_player_fullscreen(cx);
                self.watch_party_title(cx);
            }
        }
        cx.notify();
    }

    /// Over the pages. The player says the same in its own place.
    fn party_toast(&mut self, message: String) {
        if self.commands.is_none() {
            self.app().notify(message);
        }
    }

    /// `party_apply_sync_action`: the player goes along with the others.
    fn follow_party(&mut self, action: PlayerSyncAction, cx: &mut Context<Self>) {
        let Some(player) = &self.commands else { return };
        let command = match action {
            PlayerSyncAction::SetPaused(paused) => Command::SetPaused(paused),
            PlayerSyncAction::SeekTo(at) => Command::SeekTo(at.max(0)),
            PlayerSyncAction::SetSpeed(rate) => Command::Speed(rate.into()),
            _ => return,
        };
        if let Err(reason) = player.try_send(command) {
            self.control_notice = Some((reason, Instant::now()));
        }
        cx.notify();
    }

    /// What opened in the player.
    pub(crate) fn set_party_title(&mut self, title: Title, cx: &App) {
        let party = &mut self.app().party;
        let media = title.media.clone();
        party.title = Some(title);
        party.loaded = false;
        party.sought = None;
        party.paused = None;
        let before = party.before.take();
        if let Some(room) = party.room.clone() {
            // The room goes on to the next title with its host.
            let rooms = party.state.party.as_ref().map(|room| &room.media_key);
            if before.is_some() && before.as_ref() == rooms && before != Some(media.key()) {
                room.publish_media(media, 0);
            }
            let labels = party_labels(cx);
            rt().spawn(async move { room.set_labels(labels).await });
        }
        self.party_snapshot();
    }

    /// The player lets go of what it has. Another title may follow it.
    pub(crate) fn clear_party_media(&mut self, cx: &mut Context<Self>) {
        let position = self.output.playback.reached_ms();
        let Some(a) = self.desktop.as_mut() else { return };
        a.party.ask = None;
        a.fields.playback_party_message.clear();
        let Some(room) = &a.party.room else { return };
        room.playing(None);
        let Some(title) = a.party.title.take() else { return };
        let key = title.media.key();
        a.party.before = Some(key.clone());
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(FOLLOWS).await;
                let over = this.update(cx, |v, _| {
                    let Some(a) = v.desktop.as_mut() else { return true };
                    if a.party.title.is_some() || a.party.before.as_ref() != Some(&key) {
                        return true;
                    }
                    if a.opens_something() {
                        return false;
                    }
                    a.party.before = None;
                    if let Some(room) = &a.party.room {
                        room.left(key.clone(), position);
                    }
                    true
                });
                if over.unwrap_or(true) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Tells the room where the player is. It looks four times a second.
    pub(crate) fn party_snapshot(&mut self) {
        let snapshot = self.output.playback.clone();
        let picture = self.output.picture().is_some();
        let failed = self.output.error.is_some();
        let Some(party) = self.desktop.as_mut().map(|a| &mut a.party) else {
            return;
        };
        let Some(room) = &party.room else { return };
        party.loaded |= picture && !snapshot.loading && snapshot.duration_ms > 0;
        let playing = party.title.clone().filter(|_| !failed).map(|title| Playing {
            snapshot,
            loaded: party.loaded,
            media: Some(title.media),
            stream: title.stream,
        });
        room.playing(playing);
    }

    /// The room's own title plays here.
    pub(crate) fn party_synced(&self) -> bool {
        self.desktop.as_ref().is_some_and(|a| a.party.panel.synced)
    }
    /// It does, and only the host may pause and seek.
    pub(crate) fn party_timeline_locked(&self) -> bool {
        let party = self.desktop.as_ref().map(|a| &a.party);
        self.party_synced()
            && party
                .and_then(|party| party.state.party.as_ref())
                .is_some_and(|party| !party.can_control)
    }

    /// Whether the room answers to a control itself (`handle_player_control_block`).
    pub(crate) fn party_dispatch(&mut self, command: Command) -> bool {
        let Some(room) = self.party_room().filter(|_| self.party_synced()) else {
            return false;
        };
        let _runtime = rt().enter();
        let playback = &self.output.playback;
        let (at, duration, ended) = (playback.position_ms, playback.duration_ms, playback.ended);
        let party = &self.app().party;
        let now = |asked: Option<(i64, Instant)>| asked.filter(|(_, when)| when.elapsed() < SETTLES);
        let from = now(party.sought).map_or(at, |(to, _)| to);
        let was = party.paused.filter(|(_, when)| when.elapsed() < SETTLES);
        let was = ended || was.map_or(self.output.playback.paused, |(paused, _)| paused);
        let command = meant(command, was, from, duration);
        // Who only follows pauses and rewinds for themselves.
        let own = match command {
            Command::SetPaused(paused) if paused == was => return false,
            Command::SetPaused(_) => room.control("toggle", 0.),
            Command::SeekTo(to) => room.control("scrubFinish", to as f64),
            Command::Speed(rate) => room.control("speed", rate),
            _ => return false,
        };
        if own {
            return true;
        }
        let when = Instant::now();
        let party = &mut self.app().party;
        match command {
            Command::SetPaused(paused) => {
                party.paused = Some((paused, when));
                room.publish(paused, if ended && !paused { 0 } else { from }, None);
            }
            Command::SeekTo(to) => {
                party.sought = Some((to, when));
                room.publish(was, to, None);
            }
            Command::Speed(rate) => room.publish(was, from, Some(rate as f32)),
            _ => {}
        }
        // It starts over by itself.
        self.play(if ended && matches!(command, Command::SetPaused(false)) {
            Command::Toggle
        } else {
            command
        });
        true
    }

    /// `handlePartyMediaChange`: the host went on to another title, and the player goes along.
    fn follow_party_title(&mut self, cx: &mut Context<Self>) {
        let playing = self.commands.is_some();
        let party = &self.app().party;
        let (Some(room), Some(own)) = (&party.state.party, &party.title) else {
            return;
        };
        if !playing || room.media_key == own.media.key() {
            return;
        }
        let media = room.media.clone();
        let ours = media.meta_id == own.media.meta_id && media.season.is_some() && media.episode.is_some();
        let same = |video: &nuvio_core::meta::MetaVideo| {
            video.season == media.season && video.episode == media.episode
        };
        if ours && self.next_episode_is(same) {
            self.play_next_with_party(cx);
            return;
        }
        let video = self.playback_route().filter(|_| ours).and_then(|(meta, _, _)| {
            let video = meta.videos.iter().find(|video| same(video))?;
            Some(video.id.clone())
        });
        match video {
            Some(video) => self.pick_next_episode_source(video, cx),
            None => {
                self.clear_playback_panel();
                self.app().party.panel_chat = false;
                self.panel = Some(crate::Panel::Party);
            }
        }
    }

    /// The chat is on screen, so nothing in it stays unread.
    pub(crate) fn sync_party_chat(&mut self) {
        let in_player = self.commands.is_some();
        let chat = self.party_panel_chat() && self.pip.is_none();
        let Some(a) = self.desktop.as_mut() else { return };
        let page = !in_player && matches!(a.page, Page::Party) && a.party.lobby.shows_chat(&a.party.state);
        let open = page || in_player && chat && a.party.state.party.is_some();
        if std::mem::replace(&mut a.party.chat_told, open) != open
            && let Some(room) = a.party.room.clone()
        {
            rt().spawn(async move { room.show_chat(open).await });
        }
    }

    pub(super) fn send_party_message(&mut self, field: Field) {
        let Some(room) = self.party_room() else { return };
        let written = self.app().fields.get_mut(field);
        let text = written.trim().to_owned();
        if text.is_empty() {
            return;
        }
        written.clear();
        self.app().fields.focus_on(field);
        rt().spawn(async move { room.say(text).await });
    }
    pub(crate) fn repeat_party_message(&mut self, key: String) {
        if let Some(room) = self.party_room() {
            rt().spawn(async move { room.say_again(key).await });
        }
    }

    /// `copyPartyInvite`.
    pub(crate) fn copy_party_invite(&mut self, cx: &mut Context<Self>) {
        let Some(room) = self.party_room() else { return };
        let Some(party) = &self.app().party.state.party else {
            return;
        };
        let link = room.invite_link(&party.code);
        self.copy_invite(link, cx);
    }
    fn copy_invite(&mut self, link: String, cx: &mut Context<Self>) {
        let party = &mut self.app().party;
        let code = party.state.party.as_ref().map(|party| party.code.clone());
        party.copied = Some(Instant::now());
        let text = match code.as_deref().and_then(|code| code.split_at_checked(3)) {
            Some((first, last)) => said(cx, "party_invite_message", &[&format!("{first}-{last}"), &link]),
            None => link,
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let copied = crate::locale::tr(cx, "party_invite_copied", "Invite copied").to_owned();
        if self.commands.is_some() {
            self.toast(copied, None, cx);
        } else {
            self.app().notify(copied);
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn ask_party(&mut self, ask: Ask, window: &mut Window, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.app().party.ask = Some((ask, focus));
        cx.notify();
    }
    /// The question is answered with yes.
    pub(crate) fn confirm_party(&mut self, cx: &mut Context<Self>) {
        let Some((ask, _)) = self.app().party.ask.take() else {
            return;
        };
        if let Some(room) = self.party_room() {
            match ask {
                Ask::Remove { id, .. } => drop(rt().spawn(async move { room.remove(id).await })),
                Ask::End => {
                    self.panel = None;
                    rt().spawn(async move { room.end().await });
                }
                Ask::Switch => self.press_party("partySwitch", false),
            }
        }
        cx.notify();
    }

    /// A button of the player's panel, by the name the release gives it.
    pub(crate) fn press_party(&mut self, name: &'static str, on: bool) {
        if let Some(room) = self.party_room() {
            let _runtime = rt().enter();
            room.press(name, on);
        }
    }

    /// `openPartyMedia`: the sources of the room's title, to choose one from, where the room is.
    pub(super) fn watch_party_title(&mut self, cx: &mut Context<Self>) {
        let Some(room) = self.party_room() else { return };
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let Some(media) = a.party.state.party.as_ref().map(|party| party.media.clone()) else {
            return;
        };
        let find = async move {
            let position = room.position(&media).await;
            let known = data.meta(&media.meta_type, &media.meta_id).await;
            let (meta, video) = placed(known.unwrap_or_else(|_| bare(&media)), &media);
            Ok((Arc::new(meta), video, position, data.profile))
        };
        self.job(find, cx, |v, (meta, video, position, profile), cx| {
            if matches!(v.app().page, Page::Party) {
                v.back_screen(cx);
            }
            let resume = continue_watching::Resume {
                profile,
                parent: meta.id.clone(),
                video: video.clone(),
                position: position.unwrap_or_default(),
                restart: position.is_none(),
                fraction: None,
                party: true,
            };
            v.app().home.continue_resume = Some(resume);
            v.streams_by_hand(meta, video, cx);
        });
    }
}

fn party_labels(cx: &App) -> BTreeMap<String, String> {
    let text = |(name, key): &(&str, &str)| (name.to_string(), crate::locale::tr(cx, key, "").to_owned());
    LABELS.iter().map(text).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> WatchProgressPlaybackSession {
        WatchProgressPlaybackSession {
            content_type: "series".into(),
            parent_meta_type: "series".into(),
            parent_meta_id: "tt1".into(),
            video_id: "tt1:1:2".into(),
            title: "Title".into(),
            season_number: Some(1),
            episode_number: Some(2),
            ..Default::default()
        }
    }

    #[test]
    fn a_stream_is_only_shared_from_an_address_the_others_reach() {
        let row = StreamItem {
            name: Some("Stream".into()),
            ..Default::default()
        };
        let of = |url: &str| title(&session(), Some(&row), url, &["Referer: https://a.test/".into()]);
        let open = of("https://files.test/video.mkv");
        assert_eq!(open.media.key(), "series|tt1|1|2");
        let stream = open.stream.unwrap();
        assert_eq!(stream.media_key, "series|tt1|1|2");
        assert_eq!(stream.headers["Referer"], "https://a.test/");
        assert!(of("http://127.0.0.1:9000/video.mkv").stream.is_none());
        assert!(of("file:///video.mkv").stream.is_none());
        assert!(
            title(&session(), None, "https://files.test/video.mkv", &[])
                .stream
                .is_none()
        );
    }

    #[test]
    fn the_rooms_episode_is_found_or_added() {
        let media = title(&session(), None, "", &[]).media;
        let video = |id: &str, episode| nuvio_core::meta::MetaVideo {
            id: id.into(),
            season: Some(1),
            episode: Some(episode),
            ..Default::default()
        };
        let mut meta = bare(&media);
        assert_eq!(placed(meta.clone(), &media).1, "tt1:1:2");
        assert_eq!(placed(meta.clone(), &media).0.videos.len(), 1);
        meta.videos = vec![video("other:1", 1), video("other:2", 2)];
        assert_eq!(placed(meta.clone(), &media).1, "other:2", "by its number");
        meta.videos.push(video("tt1:1:2", 3));
        assert_eq!(placed(meta, &media).1, "tt1:1:2", "by its id first");
        let movie = PartyMedia {
            meta_id: "tt2".into(),
            meta_type: "movie".into(),
            ..Default::default()
        };
        assert_eq!(placed(bare(&movie), &movie).1, "tt2");
    }

    #[test]
    fn the_others_are_told_a_state_and_a_place() {
        let of = |command| meant(command, true, 5_000, 60_000);
        assert!(matches!(of(Command::Toggle), Command::SetPaused(false)));
        assert!(matches!(of(Command::SeekBy(-10_000)), Command::SeekTo(0)));
        assert!(matches!(of(Command::SeekBy(10_000)), Command::SeekTo(15_000)));
        assert!(matches!(of(Command::SeekTo(90_000)), Command::SeekTo(60_000)));
        let unknown = meant(Command::SeekTo(90_000), true, 0, 0);
        assert!(matches!(unknown, Command::SeekTo(90_000)));
        assert!(matches!(of(Command::Speed(1.5)), Command::Speed(1.5)));
    }

    #[test]
    fn a_room_goes_on_while_somebody_else_watches_it() {
        let there = |status: &str, key: &str| nuvio_gpui_party::Presence {
            status: status.into(),
            media_key: Some(key.into()),
            behind_ms: None,
        };
        let mut room = nuvio_gpui_party::Party {
            member_id: "me".into(),
            media_key: "movie|tt1||".into(),
            presence: [("me".into(), there("ready", "movie|tt1||"))].into(),
            ..Default::default()
        };
        assert!(!room.others_watch());
        room.presence.insert("a".into(), there("ready", "movie|tt2||"));
        room.presence.insert("b".into(), there("browsing", "movie|tt1||"));
        assert!(!room.others_watch());
        room.presence.insert("c".into(), there("behind", "movie|tt1||"));
        assert!(room.others_watch());
    }

    #[test]
    fn times_are_short_until_an_hour() {
        assert_eq!(clock(65_000), "01:05");
        assert_eq!(clock(3_725_000), "1:02:05");
        assert_eq!(clock(-5), "00:00");
    }
}
