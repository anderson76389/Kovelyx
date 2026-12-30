//! Watch Party shell bridge (`nuvio-party` + Tauri commands/events + overlay routing).
//!
//! Mock-only until the user's explicit approval for a real backend check: this module never
//! logs invite codes, party ids, tokens, device ids or URLs.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use nuvio_party::{
    ActiveParty, OwnSeek, PartyChatMessage, PartyChatService, PartyChatSnapshot, PartyChatStatus,
    PartyCompanion, PartyCompanionError, PartyCompanionState, PartyError, PartyEvent, PartyIdentity,
    PartyMedia, PartyMemberStatus, PartyNotice, PartyPlayback, PartyRealtime, PartyRepository,
    PartyRepositoryConfig, PartyRepositoryEvent, PartyRepositorySnapshot, PartyRpc, PartySync, PartyTimings,
    PlayerSyncAction, PlayerSyncInput, PlayerSyncLoop, PlayerSyncMessage, PlayerSyncSnapshot,
    SupabasePartyRealtime, SupabasePartyRpc, is_valid_party_code, normalize_party_code, party_chat_rows,
    party_invite_link as build_invite_link,
};
use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Mutex;
use tokio::task::AbortHandle;

use crate::auth::{PartyServerConfig, Shell as AuthShell};
use crate::player_host::PlayerHost;

pub const EVENT_PARTY_STATE: &str = "party-state";
pub const EVENT_PARTY_EVENT: &str = "party-event";
pub const EVENT_PARTY_NOTICE: &str = "party-notice";
pub const EVENT_PARTY_OVERLAY: &str = "party-overlay-event";

type TokenSlot = Arc<StdMutex<Option<String>>>;
type TokenProvider = Arc<dyn Fn() -> Option<String> + Send + Sync>;

#[derive(Default)]
struct Inner {
    configured: bool,
    server_supported: bool,
    signed_in_non_anonymous: bool,
    custom_server: bool,
    enabled: Option<bool>,
    profile: Option<PartyProfileView>,
    chat_open: bool,
    repository: Option<Arc<PartyRepository>>,
    companion: Option<Arc<PartyCompanion>>,
    repo_tasks: Vec<AbortHandle>,
    companion_tasks: Vec<AbortHandle>,
    controls_labels: BTreeMap<String, String>,
    panel_token: u64,
    message: String,
    message_token: u64,
    notice: Option<(PartyNotice, i64)>,
    player_sync: Option<PlayerSyncLoop>,
    player_party_synced: bool,
    player_can_control: bool,
}

pub struct PartyShell {
    token: TokenSlot,
    inner: Mutex<Inner>,
}

impl Default for PartyShell {
    fn default() -> Self {
        Self {
            token: Arc::new(StdMutex::new(None)),
            inner: Mutex::new(Inner::default()),
        }
    }
}

impl PartyShell {
    fn token_provider(&self) -> TokenProvider {
        let slot = Arc::clone(&self.token);
        Arc::new(move || slot.lock().unwrap_or_else(|error| error.into_inner()).clone())
    }

    /// Aborts local tasks on app exit; remote sessions are not touched.
    pub fn shutdown(&self) {
        if let Ok(mut inner) = self.inner.try_lock() {
            for task in inner.repo_tasks.drain(..) {
                task.abort();
            }
            for task in inner.companion_tasks.drain(..) {
                task.abort();
            }
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartyProfileView {
    pub profile_index: Option<i32>,
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub avatar_id: Option<String>,
    pub avatar_color: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartyMemberView {
    pub id: String,
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub avatar_color: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartyPresenceView {
    pub member_id: String,
    pub status: String,
    pub media_key: Option<String>,
    pub behind_ms: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartyPartyView {
    pub id: String,
    pub code: String,
    pub member_id: String,
    pub host_member_id: Option<String>,
    pub members: Vec<PartyMemberView>,
    pub presence: BTreeMap<String, PartyPresenceView>,
    pub media: Value,
    pub media_key: String,
    pub max_members: i32,
    pub connected: bool,
    pub host_only: bool,
    pub sharing: bool,
    pub is_host: bool,
    pub can_control: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartyChatMessageView {
    pub key: String,
    pub id: Option<i64>,
    pub member_id: String,
    pub name: String,
    pub avatar_url: Option<String>,
    pub avatar_color: Option<String>,
    pub body: String,
    pub sent_at: i64,
    pub mine: bool,
    pub client_id: Option<String>,
    pub status: String,
    pub starts_group: bool,
    pub ends_group: bool,
    pub show_time: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartyChatView {
    pub ready: bool,
    pub unread: usize,
    pub draft: String,
    pub messages: Vec<PartyChatMessageView>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartyCompanionLinkView {
    pub party_id: String,
    pub member_id: String,
    pub members: Vec<PartyMemberView>,
    pub media: Value,
    pub connected: bool,
    pub reconnecting: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartyCompanionView {
    pub link: Option<PartyCompanionLinkView>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartyStateView {
    pub configured: bool,
    pub server_supported: bool,
    pub enabled: Option<bool>,
    pub available: bool,
    pub can_use: bool,
    pub signed_in_non_anonymous: bool,
    pub custom_server: bool,
    pub busy: bool,
    pub party: Option<PartyPartyView>,
    pub playback: Option<Value>,
    pub shared_stream: Option<Value>,
    pub chat: PartyChatView,
    pub chat_open: bool,
    pub companion: PartyCompanionView,
    pub profile: Option<PartyProfileView>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartyCommandResponse {
    pub error: Option<String>,
    pub state: PartyStateView,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartyPreviewView {
    pub media: Option<Value>,
    pub host: Option<PartyMemberView>,
    pub members: i32,
    pub max_members: i32,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartyEventView {
    pub kind: String,
    pub member_name: Option<String>,
    pub host_only: Option<bool>,
    pub media_title: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartyNoticeView {
    pub name: String,
    pub action: String,
    pub position_ms: i64,
    pub rate: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OverlayControl {
    Start,
    Switch,
    CopyInvite,
    ChatVisible(bool),
    HostOnly(bool),
    Sharing(bool),
    Leave,
    End,
    CatchUp,
    Watch,
    ChatSend(String),
    ChatRetry(String),
    RemoveMember(String),
}

/// Parses the `party.js` overlay events (dynamic ones use the same base64url prefix encoding).
pub fn parse_overlay_control(name: &str) -> Option<OverlayControl> {
    if let Some(encoded) = name.strip_prefix("partyChatSend:") {
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(encoded)
            .ok()?;
        let text = String::from_utf8(bytes).ok()?;
        if text.trim().is_empty() {
            return None;
        }
        return Some(OverlayControl::ChatSend(text));
    }
    if let Some(key) = name.strip_prefix("partyChatRetry:") {
        if key.is_empty() {
            return None;
        }
        return Some(OverlayControl::ChatRetry(key.to_owned()));
    }
    if let Some(member_id) = name.strip_prefix("partyRemoveMember:") {
        if member_id.is_empty() {
            return None;
        }
        return Some(OverlayControl::RemoveMember(member_id.to_owned()));
    }
    Some(match name {
        "partyStart" => OverlayControl::Start,
        "partySwitch" => OverlayControl::Switch,
        "partyCopyInvite" => OverlayControl::CopyInvite,
        "partyLeave" => OverlayControl::Leave,
        "partyEnd" => OverlayControl::End,
        "partyCatchUp" => OverlayControl::CatchUp,
        "partyWatch" => OverlayControl::Watch,
        "partyChatVisible" => OverlayControl::ChatVisible(false),
        "partyHostOnly" => OverlayControl::HostOnly(false),
        "partySharing" => OverlayControl::Sharing(false),
        _ => return None,
    })
}

pub fn parse_member_status(value: &str) -> Option<PartyMemberStatus> {
    Some(match value {
        "browsing" => PartyMemberStatus::Browsing,
        "loading" => PartyMemberStatus::Loading,
        "buffering" => PartyMemberStatus::Buffering,
        "ready" => PartyMemberStatus::Ready,
        "behind" => PartyMemberStatus::Behind,
        _ => return None,
    })
}

pub fn party_error_code(error: PartyError) -> &'static str {
    match error {
        PartyError::NotFound => "party_not_found",
        PartyError::Full => "party_full",
        PartyError::Removed => "removed",
        PartyError::Ended => "party_ended",
        PartyError::RateLimited => "rate_limited",
        PartyError::SignInRequired => "sign_in_required",
        PartyError::Unavailable => "unavailable",
        PartyError::Network => "network",
    }
}

fn member_status_code(status: &PartyMemberStatus) -> &'static str {
    match status {
        PartyMemberStatus::Browsing => "browsing",
        PartyMemberStatus::Loading => "loading",
        PartyMemberStatus::Buffering => "buffering",
        PartyMemberStatus::Ready => "ready",
        PartyMemberStatus::Behind => "behind",
    }
}

fn chat_status_code(status: PartyChatStatus) -> &'static str {
    match status {
        PartyChatStatus::Sent => "sent",
        PartyChatStatus::Sending => "sending",
        PartyChatStatus::Failed => "failed",
    }
}

fn member_view(member: &nuvio_party::PartyMember) -> PartyMemberView {
    PartyMemberView {
        id: member.id.clone(),
        display_name: member.display_name.clone(),
        avatar_url: member.avatar_url.clone(),
        avatar_color: member.avatar_color.clone(),
    }
}

fn party_view(party: &ActiveParty) -> PartyPartyView {
    let members = party.members.iter().map(member_view).collect();
    let presence = party
        .presence
        .iter()
        .map(|(id, value)| {
            (
                id.clone(),
                PartyPresenceView {
                    member_id: value.member_id.clone(),
                    status: member_status_code(&value.status).to_owned(),
                    media_key: value.media_key.clone(),
                    behind_ms: value.behind_ms,
                },
            )
        })
        .collect();
    PartyPartyView {
        id: party.id.clone(),
        code: party.code.clone(),
        member_id: party.member_id.clone(),
        host_member_id: party.host_member_id.clone(),
        members,
        presence,
        media: serde_json::to_value(&party.media).unwrap_or(Value::Null),
        media_key: party.media.key(),
        max_members: party.max_members,
        connected: party.connected,
        host_only: party.host_only,
        sharing: party.sharing,
        is_host: party.is_host(),
        can_control: party.can_control(),
    }
}

fn chat_message_views(messages: &[PartyChatMessage]) -> Vec<PartyChatMessageView> {
    let rows = party_chat_rows(messages);
    messages
        .iter()
        .zip(rows)
        .map(|(message, row)| PartyChatMessageView {
            key: message.key.clone(),
            id: message.id,
            member_id: message.member_id.clone(),
            name: message.name.clone(),
            avatar_url: message.avatar_url.clone(),
            avatar_color: message.avatar_color.clone(),
            body: message.body.clone(),
            sent_at: message.sent_at,
            mine: message.mine,
            client_id: message.client_id.clone(),
            status: chat_status_code(message.status).to_owned(),
            starts_group: row.starts_group,
            ends_group: row.ends_group,
            show_time: row.show_time,
        })
        .collect()
}

fn chat_view(snapshot: &PartyChatSnapshot, ready: bool) -> PartyChatView {
    PartyChatView {
        ready,
        unread: snapshot.unread,
        draft: snapshot.draft.clone(),
        messages: chat_message_views(&snapshot.messages),
    }
}

fn companion_view(state: &PartyCompanionState) -> PartyCompanionView {
    PartyCompanionView {
        link: state.link.as_ref().map(|link| PartyCompanionLinkView {
            party_id: link.party_id.clone(),
            member_id: link.member_id.clone(),
            members: link.members.iter().map(member_view).collect(),
            media: serde_json::to_value(&link.media).unwrap_or(Value::Null),
            connected: link.connected,
            reconnecting: link.reconnecting,
        }),
        error: state.error.map(|error| match error {
            PartyCompanionError::SeatLeft => "seat_left".to_owned(),
            PartyCompanionError::Ended => "ended".to_owned(),
        }),
    }
}

fn event_view(event: &PartyEvent) -> PartyEventView {
    match event {
        PartyEvent::MemberJoined(name) => PartyEventView {
            kind: "member_joined".into(),
            member_name: Some(name.clone()),
            host_only: None,
            media_title: None,
        },
        PartyEvent::MemberLeft(name) => PartyEventView {
            kind: "member_left".into(),
            member_name: Some(name.clone()),
            host_only: None,
            media_title: None,
        },
        PartyEvent::Removed => PartyEventView {
            kind: "removed".into(),
            member_name: None,
            host_only: None,
            media_title: None,
        },
        PartyEvent::Ended => PartyEventView {
            kind: "ended".into(),
            member_name: None,
            host_only: None,
            media_title: None,
        },
        PartyEvent::MediaChanged(media) => PartyEventView {
            kind: "media_changed".into(),
            member_name: None,
            host_only: None,
            media_title: Some(media.title.clone()),
        },
        PartyEvent::ControlChanged(host_only) => PartyEventView {
            kind: "control_changed".into(),
            member_name: None,
            host_only: Some(*host_only),
            media_title: None,
        },
    }
}

fn notice_view(notice: &PartyNotice) -> PartyNoticeView {
    PartyNoticeView {
        name: notice.name.clone(),
        action: match notice.action {
            nuvio_party::PartyAction::Paused => "paused".into(),
            nuvio_party::PartyAction::Resumed => "resumed".into(),
            nuvio_party::PartyAction::Seeked => "seeked".into(),
            nuvio_party::PartyAction::Speed => "speed".into(),
        },
        position_ms: notice.position_ms,
        rate: notice.rate,
    }
}

fn profile_initial(name: &str) -> String {
    name.chars()
        .find(|character| !character.is_whitespace())
        .map(|character| character.to_uppercase().to_string())
        .unwrap_or_default()
}

#[derive(Clone, Default)]
struct OverlayRuntime {
    labels: BTreeMap<String, String>,
    panel_token: u64,
    message: String,
    message_token: u64,
    notice: Option<PartyNotice>,
    player_media: Option<PartyMedia>,
    synced: bool,
    behind: bool,
    behind_ms: Option<i64>,
    should_play: bool,
    shared_stream_available: bool,
    chat_visible: bool,
    waiting_names: Vec<String>,
    playback_waiting: bool,
}

fn label(labels: &BTreeMap<String, String>, key: &str) -> String {
    labels.get(key).cloned().unwrap_or_default()
}

pub(crate) fn format_template(template: &str, params: &[String]) -> String {
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    let mut sequential = 0usize;
    while index < chars.len() {
        if chars[index] == '%' {
            if index + 1 < chars.len() && chars[index + 1] == '%' {
                out.push('%');
                index += 2;
                continue;
            }
            let mut end = index + 1;
            while end < chars.len() && chars[end].is_ascii_digit() {
                end += 1;
            }
            let type_index = if end < chars.len() && chars[end] == '$' {
                end + 1
            } else {
                end
            };
            if type_index < chars.len() && matches!(chars[type_index], 's' | 'd') {
                let position = if end > index + 1 {
                    chars[index + 1..end]
                        .iter()
                        .collect::<String>()
                        .parse::<usize>()
                        .unwrap_or(1)
                } else {
                    sequential += 1;
                    sequential
                };
                if position >= 1
                    && let Some(value) = params.get(position - 1)
                {
                    out.push_str(value);
                    index = type_index + 1;
                    continue;
                }
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

fn format_playback_time(position_ms: i64) -> String {
    let total_seconds = (position_ms.max(0)) / 1000;
    let seconds = total_seconds % 60;
    let minutes = (total_seconds / 60) % 60;
    let hours = total_seconds / 3600;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

fn format_local_time(epoch_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(epoch_ms)
        .map(|value| value.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

fn party_media_episode_label(media: &PartyMedia, labels: &BTreeMap<String, String>) -> Option<String> {
    let season = media.season?;
    let episode = media.episode?;
    let template = labels.get("episodeFormat")?;
    let base = format_template(template, &[season.to_string(), episode.to_string()]);
    let episode_title = media
        .episode_title
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    Some(match episode_title {
        Some(title) => format!("{base} · {title}"),
        None => base,
    })
}

fn party_media_display_title(media: &PartyMedia, labels: &BTreeMap<String, String>) -> String {
    match party_media_episode_label(media, labels) {
        Some(episode) => {
            if media.title.trim().is_empty() {
                episode
            } else {
                format!("{} · {episode}", media.title)
            }
        }
        None => media.title.clone(),
    }
}

fn notice_text(notice: &PartyNotice, labels: &BTreeMap<String, String>) -> String {
    match notice.action {
        nuvio_party::PartyAction::Paused => {
            format_template(&label(labels, "actionPaused"), std::slice::from_ref(&notice.name))
        }
        nuvio_party::PartyAction::Resumed => format_template(
            &label(labels, "actionResumed"),
            std::slice::from_ref(&notice.name),
        ),
        nuvio_party::PartyAction::Seeked => format_template(
            &label(labels, "actionSeeked"),
            &[notice.name.clone(), format_playback_time(notice.position_ms)],
        ),
        nuvio_party::PartyAction::Speed => format_template(
            &label(labels, "actionSpeed"),
            &[notice.name.clone(), format!("{}x", notice.rate)],
        ),
    }
}

fn party_event_message(event: &PartyEvent, labels: &BTreeMap<String, String>) -> String {
    match event {
        PartyEvent::MemberJoined(name) => {
            format_template(&label(labels, "memberJoined"), std::slice::from_ref(name))
        }
        PartyEvent::MemberLeft(name) => {
            format_template(&label(labels, "memberLeft"), std::slice::from_ref(name))
        }
        PartyEvent::Removed => label(labels, "removed"),
        PartyEvent::Ended => label(labels, "ended"),
        PartyEvent::MediaChanged(media) => {
            format_template(&label(labels, "mediaChanged"), std::slice::from_ref(&media.title))
        }
        PartyEvent::ControlChanged(host_only) => label(
            labels,
            if *host_only {
                "controlHostOnly"
            } else {
                "controlEveryone"
            },
        ),
    }
}

fn error_label(code: &str, labels: &BTreeMap<String, String>) -> String {
    let key = match code {
        "party_not_found" => "errorNotFound",
        "party_full" => "errorFull",
        "removed" => "errorRemoved",
        "party_ended" => "errorEnded",
        "rate_limited" => "errorRateLimited",
        "sign_in_required" | "profile_required" => "signInRequired",
        "unavailable" | "party_active" => "unavailable",
        _ => "errorNetwork",
    };
    label(labels, key)
}

fn overlay_party_value(view: &PartyStateView, runtime: &OverlayRuntime) -> Value {
    let labels = &runtime.labels;
    let party = view.party.as_ref();
    let active = party.is_some();
    let player_key = runtime
        .player_media
        .as_ref()
        .map(PartyMedia::key)
        .unwrap_or_default();
    let elsewhere = party.is_some_and(|party| {
        runtime.player_media.is_some() && (!runtime.synced || party.media_key != player_key)
    });
    let connected = party.is_some_and(|party| party.connected);
    let media_key = party.map(|party| party.media_key.as_str()).unwrap_or("");
    let members: Vec<Value> = party
        .map(|party| {
            party
                .members
                .iter()
                .map(|member| {
                    let presence = party.presence.get(&member.id);
                    let presence_state = match presence {
                        None => "offline",
                        Some(presence) => {
                            if presence.media_key.as_deref() != Some(media_key) {
                                "away"
                            } else {
                                match presence.status.as_str() {
                                    "ready" => "watching",
                                    "loading" | "buffering" => "busy",
                                    _ => "away",
                                }
                            }
                        }
                    };
                    let status = match presence {
                        None => label(labels, "statusOffline"),
                        Some(presence) if presence.media_key.as_deref() != Some(media_key) => {
                            if presence.status == "browsing" {
                                label(labels, "statusChoosing")
                            } else {
                                label(labels, "statusElsewhere")
                            }
                        }
                        Some(presence) => match presence.status.as_str() {
                            "ready" | "behind" => {
                                if presence.status == "behind" {
                                    format_template(
                                        &label(labels, "behind"),
                                        &[format_playback_time(presence.behind_ms.unwrap_or(0))],
                                    )
                                } else {
                                    label(labels, "statusReady")
                                }
                            }
                            "buffering" => label(labels, "statusBuffering"),
                            "loading" => label(labels, "statusLoading"),
                            _ => label(labels, "statusChoosing"),
                        },
                    };
                    let is_host = party.host_member_id.as_deref() == Some(member.id.as_str());
                    let you_label = label(labels, "you");
                    let display_name = if member.id == party.member_id {
                        format!("{} ({you_label})", member.display_name)
                    } else {
                        member.display_name.clone()
                    };
                    json!({
                        "id": member.id,
                        "name": display_name,
                        "initial": profile_initial(&member.display_name),
                        "imageUrl": member.avatar_url.clone().unwrap_or_default(),
                        "color": member.avatar_color.clone().unwrap_or_default(),
                        "isHost": is_host,
                        "status": status,
                        "presence": presence_state,
                        "canRemove": party.is_host && !is_host && member.id != party.member_id,
                        "removeTitle": format_template(
                            &label(labels, "removeTitle"),
                            std::slice::from_ref(&member.display_name)
                        )
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let chat_ready = active && runtime.chat_visible;
    let messages: Vec<Value> = if chat_ready {
        view.chat
            .messages
            .iter()
            .map(|message| {
                json!({
                    "key": message.key,
                    "memberId": message.member_id,
                    "name": message.name,
                    "initial": profile_initial(&message.name),
                    "imageUrl": message.avatar_url.clone().unwrap_or_default(),
                    "color": message.avatar_color.clone().unwrap_or_default(),
                    "body": message.body,
                    "time": if message.show_time { format_local_time(message.sent_at) } else { String::new() },
                    "mine": message.mine,
                    "sent": message.status == "sent",
                    "failed": message.status == "failed",
                    "startsGroup": message.starts_group,
                    "endsGroup": message.ends_group,
                    "showTime": message.show_time
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    let notice_active = runtime.notice.is_some();
    let waiting = !runtime.waiting_names.is_empty();
    let pill_pinned =
        active && (waiting || !connected || notice_active || (runtime.behind && !runtime.should_play));
    let pill_message = if !active {
        String::new()
    } else if !connected {
        label(labels, "reconnecting")
    } else if waiting {
        format_template(&label(labels, "waitingFor"), &[runtime.waiting_names.join(", ")])
    } else if runtime.playback_waiting {
        label(labels, "waiting")
    } else if let Some(notice) = &runtime.notice {
        notice_text(notice, labels)
    } else if runtime.behind && !runtime.should_play {
        label(labels, "pausedForYou")
    } else if runtime.behind {
        format_template(
            &label(labels, "behind"),
            &[format_playback_time(runtime.behind_ms.unwrap_or(0))],
        )
    } else {
        String::new()
    };
    let party_core_media =
        party.and_then(|party| serde_json::from_value::<PartyMedia>(party.media.clone()).ok());
    let party_title = party_core_media
        .as_ref()
        .map(|media| party_media_display_title(media, labels))
        .unwrap_or_default();
    let player_title = runtime
        .player_media
        .as_ref()
        .map(|media| party_media_display_title(media, labels))
        .unwrap_or_default();
    let can_switch = elsewhere && party.is_some_and(|party| party.is_host) && runtime.player_media.is_some();
    let now_watching = if elsewhere {
        format_template(&label(labels, "nowWatching"), &[party_title])
    } else {
        String::new()
    };
    let switch_label = if can_switch {
        format_template(&label(labels, "switch"), std::slice::from_ref(&player_title))
    } else {
        String::new()
    };
    let switch_message = if can_switch {
        format_template(&label(labels, "switchMessage"), &[player_title])
    } else {
        String::new()
    };
    let share_note = if party.is_some_and(|party| party.sharing) && !runtime.shared_stream_available {
        label(labels, "shareUnavailable")
    } else {
        String::new()
    };
    let behind_title = if active && runtime.behind {
        format_template(
            &label(labels, "behindTitle"),
            &[format_playback_time(runtime.behind_ms.unwrap_or(0))],
        )
    } else {
        String::new()
    };
    let start_note = if !view.available {
        label(labels, "unavailable")
    } else if !view.can_use {
        label(labels, "signInRequired")
    } else {
        String::new()
    };
    let seats = party
        .map(|party| {
            format_template(
                &label(labels, "seats"),
                &[party.members.len().to_string(), party.max_members.to_string()],
            )
        })
        .unwrap_or_default();
    json!({
        "available": view.available,
        "active": active,
        "synced": runtime.synced,
        "panelToken": runtime.panel_token,
        "busy": view.busy,
        "canStart": view.can_use,
        "startNote": start_note,
        "profile": view.profile.as_ref().map(|profile| json!({
            "id": "",
            "name": profile.display_name,
            "initial": profile_initial(&profile.display_name),
            "imageUrl": if active { String::new() } else { profile.avatar_url.clone().unwrap_or_default() },
            "color": profile.avatar_color.clone().unwrap_or_default(),
            "isHost": false,
            "status": "",
            "presence": "",
            "canRemove": false,
            "removeTitle": ""
        })).unwrap_or_else(|| json!({})),
        "code": party.map(|party| party.code.clone()).unwrap_or_default(),
        "connected": connected,
        "isHost": party.is_some_and(|party| party.is_host),
        "hostOnly": party.is_some_and(|party| party.host_only),
        "sharing": party.is_some_and(|party| party.sharing),
        "shareNote": share_note,
        "canEnd": party.is_some_and(|party| party.is_host && party.members.len() > 1),
        "seatsLabel": seats,
        "maxMembers": party.map(|party| party.max_members).unwrap_or(0),
        "members": members,
        "behindTitle": behind_title,
        "nowWatching": now_watching,
        "switchLabel": switch_label,
        "switchMessage": switch_message,
        "pillMessage": pill_message,
        "pillPinned": pill_pinned,
        "message": runtime.message,
        "messageToken": runtime.message_token,
        "labels": labels,
        "chat": {
            "unread": view.chat.unread,
            "ready": chat_ready,
            "messages": messages
        }
    })
}

/// Pure gate for create/join/companion: `None` means usable.
pub(crate) fn gate_error(
    configured: bool,
    server_supported: bool,
    enabled: Option<bool>,
    signed_in_non_anonymous: bool,
) -> Option<&'static str> {
    if !configured || !server_supported || enabled == Some(false) {
        Some("unavailable")
    } else if !signed_in_non_anonymous {
        Some("sign_in_required")
    } else {
        None
    }
}

/// The identity of the active profile, or `None` (keep the repository's) without a configured
/// server or device id.
async fn current_identity(app: &AppHandle) -> Option<PartyIdentity> {
    let shell = app.try_state::<PartyShell>()?;
    let ctx = read_context(app, &shell, false).await.ok()?;
    if ctx.server.is_none() || ctx.device_id.is_empty() {
        return None;
    }
    Some(build_identity(&ctx.device_id, ctx.profile.as_ref()))
}

pub(crate) fn build_identity(device_id: &str, profile: Option<&PartyProfileView>) -> PartyIdentity {
    PartyIdentity::from_profile(
        device_id,
        profile.map(|profile| profile.display_name.as_str()),
        profile.and_then(|profile| profile.avatar_url.as_deref()),
        profile.and_then(|profile| profile.avatar_color.as_deref()),
        profile.and_then(|profile| profile.profile_index),
    )
}

const MEMBER_AVATAR_BUCKET: &str = "membership-profile-avatars";
const MEMBER_AVATAR_EXPIRES_SECS: u64 = 24 * 60 * 60;

#[derive(Clone, Default)]
pub(crate) struct AvatarCatalogSnapshot {
    pub standard: BTreeMap<String, String>,
    pub member: BTreeMap<String, String>,
}

pub(crate) trait AvatarUrlSigner: Send + Sync {
    fn signed_avatar_url<'a>(
        &'a self,
        bucket: &'a str,
        path: &'a str,
        expires_in_secs: u64,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send + 'a>>;
}

struct AccountAvatarSigner {
    accounts: Option<Arc<nuvio_sync::Accounts>>,
}

impl AvatarUrlSigner for AccountAvatarSigner {
    fn signed_avatar_url<'a>(
        &'a self,
        bucket: &'a str,
        path: &'a str,
        expires_in_secs: u64,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send + 'a>> {
        let accounts = self.accounts.clone();
        Box::pin(async move {
            let accounts = accounts?;
            accounts
                .create_signed_storage_url(bucket, path, expires_in_secs)
                .await
                .ok()
        })
    }
}

/// `AvatarRepository.shareableImageUrl` (`AvatarRepository.kt:80-93`):
/// 1. a normalized profile `avatarUrl` is kept only when it starts with
///    `<backend>/storage/v1/object/` (otherwise `None`, with no catalog fallback);
/// 2. otherwise `avatarId` resolves in the catalog: standard avatars use
///    `<backend>/storage/v1/object/public/avatars/<storagePath>`;
/// 3. supporter avatars use a 1-day signed URL on `membership-profile-avatars`.
pub(crate) async fn shareable_avatar_url(
    backend_url: &str,
    avatar_url: Option<&str>,
    avatar_id: Option<&str>,
    catalog: &AvatarCatalogSnapshot,
    signer: &dyn AvatarUrlSigner,
) -> Option<String> {
    let backend = backend_url.trim().trim_end_matches('/');
    let storage_prefix = format!("{backend}/storage/v1/object/");
    if let Some(url) = nuvio_sync::normalized_avatar_url(avatar_url) {
        return url.starts_with(&storage_prefix).then_some(url);
    }
    let id = avatar_id?;
    if let Some(path) = catalog.standard.get(id) {
        let path = path.trim();
        if path.is_empty() {
            return None;
        }
        if path.starts_with("https://") || path.starts_with("http://") {
            return Some(path.to_owned());
        }
        return Some(format!("{backend}/storage/v1/object/public/avatars/{path}"));
    }
    if let Some(path) = catalog.member.get(id) {
        let path = path.trim();
        if path.is_empty() {
            return None;
        }
        return signer
            .signed_avatar_url(MEMBER_AVATAR_BUCKET, path, MEMBER_AVATAR_EXPIRES_SECS)
            .await;
    }
    None
}

struct PartyContext {
    configured: bool,
    server: Option<PartyServerConfig>,
    signed_in_non_anonymous: bool,
    token: Option<String>,
    device_id: String,
    profile: Option<PartyProfileView>,
}

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

async fn read_context(
    app: &AppHandle,
    shell: &PartyShell,
    refresh_auth: bool,
) -> Result<PartyContext, String> {
    let auth = app.state::<AuthShell>();
    let server = auth.party_server()?;
    let Some(server) = server else {
        *shell.token.lock().unwrap_or_else(|error| error.into_inner()) = None;
        return Ok(PartyContext {
            configured: false,
            server: None,
            signed_in_non_anonymous: false,
            token: None,
            device_id: String::new(),
            profile: None,
        });
    };
    let accounts = auth.accounts().ok();
    let user = match &accounts {
        Some(accounts) => accounts.current_user().await,
        None => None,
    };
    let signed_in_non_anonymous = user.as_ref().is_some_and(|user| !user.is_anonymous);
    if refresh_auth
        && signed_in_non_anonymous
        && let Some(accounts) = &accounts
    {
        let _ = accounts.refresh_if_due().await;
    }
    let token = match &accounts {
        Some(accounts) => accounts.access_token().await,
        None => None,
    };
    *shell.token.lock().unwrap_or_else(|error| error.into_inner()) = token.clone();
    let profile = match &accounts {
        Some(accounts) => match accounts
            .profile_state()
            .await
            .ok()
            .and_then(|state| state.active_profile)
        {
            Some(profile) => {
                let catalog = AvatarCatalogSnapshot {
                    standard: accounts
                        .cached_avatar_catalog_items()
                        .await
                        .into_iter()
                        .map(|item| (item.id, item.storage_path))
                        .collect(),
                    member: app
                        .state::<crate::membership::MembershipShell>()
                        .member_avatar_storage_paths()
                        .into_iter()
                        .collect(),
                };
                let signer = AccountAvatarSigner {
                    accounts: Some(Arc::clone(accounts)),
                };
                let avatar_url = shareable_avatar_url(
                    &server.backend_url,
                    profile.avatar_url.as_deref(),
                    profile.avatar_id.as_deref(),
                    &catalog,
                    &signer,
                )
                .await;
                Some(PartyProfileView {
                    profile_index: Some(profile.profile_index),
                    display_name: profile.name,
                    avatar_url,
                    avatar_id: profile.avatar_id,
                    avatar_color: Some(profile.avatar_color_hex),
                })
            }
            None => None,
        },
        None => None,
    };
    let device_id = auth
        .active()
        .and_then(|api| nuvio_sync::installation_id(api.database()).ok())
        .unwrap_or_default();
    Ok(PartyContext {
        configured: true,
        server: Some(server),
        signed_in_non_anonymous,
        token,
        device_id,
        profile,
    })
}

async fn stop_companion(shell: &PartyShell) {
    let companion = {
        let mut inner = shell.inner.lock().await;
        let companion = inner.companion.take();
        for task in inner.companion_tasks.drain(..) {
            task.abort();
        }
        companion
    };
    if let Some(companion) = companion {
        companion.stop().await;
    }
}

async fn reset_repository(shell: &PartyShell) {
    let repository = {
        let mut inner = shell.inner.lock().await;
        let repository = inner.repository.take();
        for task in inner.repo_tasks.drain(..) {
            task.abort();
        }
        inner.chat_open = false;
        repository
    };
    if let Some(repository) = repository {
        repository.stop().await;
    }
}

fn spawn_repository_tasks(app: &AppHandle, repository: &Arc<PartyRepository>) -> Vec<AbortHandle> {
    let mut tasks = Vec::new();
    let event_app = app.clone();
    let event_repo = Arc::clone(repository);
    tasks.push(
        tokio::spawn(async move {
            let mut events = event_repo.subscribe();
            loop {
                match events.recv().await {
                    Ok(PartyRepositoryEvent::State) => {
                        emit_state_safe(&event_app).await;
                    }
                    Ok(PartyRepositoryEvent::Event(event)) => {
                        if let Some(shell) = event_app.try_state::<PartyShell>() {
                            let mut inner = shell.inner.lock().await;
                            let message = party_event_message(&event, &inner.controls_labels);
                            inner.message = message;
                            inner.message_token += 1;
                            if matches!(event, PartyEvent::MediaChanged(_)) {
                                inner.panel_token += 1;
                                inner.player_sync = None;
                            }
                        }
                        let _ = event_app.emit(EVENT_PARTY_EVENT, event_view(&event));
                        emit_state_safe(&event_app).await;
                    }
                    Ok(PartyRepositoryEvent::Notice(notice)) => {
                        if let Some(shell) = event_app.try_state::<PartyShell>() {
                            shell.inner.lock().await.notice = Some((notice.clone(), unix_ms()));
                        }
                        let _ = event_app.emit(EVENT_PARTY_NOTICE, notice_view(&notice));
                        emit_state_safe(&event_app).await;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        })
        .abort_handle(),
    );
    let chat = repository.chat();
    let chat_app = app.clone();
    tasks.push(
        tokio::spawn(async move {
            let mut events = chat.subscribe();
            loop {
                match events.recv().await {
                    Ok(()) => emit_state_safe(&chat_app).await,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        })
        .abort_handle(),
    );
    tasks
}

fn spawn_companion_tasks(app: &AppHandle, companion: &Arc<PartyCompanion>) -> Vec<AbortHandle> {
    let mut tasks = Vec::new();
    let event_app = app.clone();
    let event_companion = Arc::clone(companion);
    tasks.push(
        tokio::spawn(async move {
            let mut events = event_companion.subscribe();
            loop {
                match events.recv().await {
                    Ok(()) => emit_state_safe(&event_app).await,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        })
        .abort_handle(),
    );
    let chat = companion.chat();
    let chat_app = app.clone();
    tasks.push(
        tokio::spawn(async move {
            let mut events = chat.subscribe();
            loop {
                match events.recv().await {
                    Ok(()) => emit_state_safe(&chat_app).await,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        })
        .abort_handle(),
    );
    tasks
}

async fn ensure_repository(
    app: &AppHandle,
    shell: &PartyShell,
    ctx: &PartyContext,
) -> Result<Option<Arc<PartyRepository>>, String> {
    let Some(server) = &ctx.server else {
        return Ok(None);
    };
    {
        let inner = shell.inner.lock().await;
        if let Some(repository) = &inner.repository {
            repository.set_server_supports_watch_party(server.supports_watch_party);
            return Ok(Some(Arc::clone(repository)));
        }
    }
    let provider = shell.token_provider();
    let rpc = SupabasePartyRpc::new(
        &server.backend_url,
        &server.publishable_key,
        Arc::clone(&provider),
    )
    .map_err(|_| "Watch party transport unavailable".to_owned())?;
    let realtime = SupabasePartyRealtime::new(&server.backend_url, &server.publishable_key, provider)
        .map_err(|_| "Watch party transport unavailable".to_owned())?;
    let identity = build_identity(&ctx.device_id, ctx.profile.as_ref());
    let rpc: Arc<dyn PartyRpc> = Arc::new(rpc);
    let realtime: Arc<dyn PartyRealtime> = Arc::new(realtime);
    let repository = PartyRepository::new(
        rpc,
        realtime,
        PartyRepositoryConfig {
            device_id: ctx.device_id.clone(),
            identity,
            signed_in_non_anonymous: ctx.signed_in_non_anonymous,
            server_supports_watch_party: server.supports_watch_party,
            timings: PartyTimings::default(),
        },
    );
    // `PartyRepository.identity()`: each create, join and rejoin reads the active profile
    // (media servers audit MSP-05).
    let source_app = app.clone();
    repository.set_identity_source(Arc::new(move || {
        let app = source_app.clone();
        Box::pin(async move { current_identity(&app).await })
    }));
    let tasks = spawn_repository_tasks(app, &repository);
    let mut inner = shell.inner.lock().await;
    if let Some(existing) = &inner.repository {
        existing.set_server_supports_watch_party(server.supports_watch_party);
        return Ok(Some(Arc::clone(existing)));
    }
    inner.repository = Some(Arc::clone(&repository));
    inner.repo_tasks = tasks;
    Ok(Some(repository))
}

async fn emit_state_safe(app: &AppHandle) {
    let Some(shell) = app.try_state::<PartyShell>() else {
        return;
    };
    let view = build_state_view(app, &shell).await;
    let _ = app.emit(EVENT_PARTY_STATE, &view);
    push_overlay(app, &view).await;
}

async fn emit_and_return(app: &AppHandle, shell: &PartyShell) -> PartyStateView {
    let view = build_state_view(app, shell).await;
    let _ = app.emit(EVENT_PARTY_STATE, &view);
    push_overlay(app, &view).await;
    view
}

async fn overlay_runtime(app: &AppHandle, shell: &PartyShell, view: &PartyStateView) -> OverlayRuntime {
    let host = app.state::<PlayerHost>();
    let player_present = host.current().is_some();
    let player_media = host.party_current_media();
    let snapshot = host.party_snapshot();
    let (labels, panel_token, message, message_token, stored_notice, sync_state) = {
        let inner = shell.inner.lock().await;
        (
            inner.controls_labels.clone(),
            inner.panel_token,
            inner.message.clone(),
            inner.message_token,
            inner.notice.clone(),
            inner
                .player_sync
                .as_ref()
                .map(|sync| (sync.party_behind, sync.party_behind_ms, sync.should_play)),
        )
    };
    let now_ms = unix_ms();
    let notice = stored_notice.and_then(|(notice, at)| {
        if now_ms.saturating_sub(at) <= nuvio_party::PARTY_NOTICE_DURATION_MS as i64 {
            Some(notice)
        } else {
            None
        }
    });
    let party = view.party.as_ref();
    let media_key = party.map(|party| party.media_key.clone()).unwrap_or_default();
    let player_key = player_media.as_ref().map(PartyMedia::key).unwrap_or_default();
    let synced = party.is_some() && player_present && !player_key.is_empty() && player_key == media_key;
    let shared_stream_available = party.is_some() && host.party_current_stream(&media_key).is_some();
    let playback_waiting = view
        .playback
        .as_ref()
        .and_then(|playback| playback.get("waiting"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let playback_paused = view
        .playback
        .as_ref()
        .and_then(|playback| playback.get("paused"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let waiting_names = if playback_waiting && playback_paused {
        party
            .map(|party| {
                party
                    .members
                    .iter()
                    .filter(|member| {
                        member.id != party.member_id
                            && party.presence.get(&member.id).is_some_and(|presence| {
                                matches!(presence.status.as_str(), "loading" | "buffering")
                                    && presence.media_key.as_deref() == Some(media_key.as_str())
                            })
                    })
                    .map(|member| member.display_name.clone())
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let (behind, behind_ms, should_play) = match sync_state {
        Some((behind, behind_ms, should_play)) => (behind, behind_ms, should_play),
        None => (
            false,
            None,
            snapshot
                .map(|(snapshot, _)| snapshot.is_playing())
                .unwrap_or(false),
        ),
    };
    let chat_visible = view.chat_open && party.is_some();
    OverlayRuntime {
        labels,
        panel_token,
        message,
        message_token,
        notice,
        player_media,
        synced,
        behind,
        behind_ms,
        should_play,
        shared_stream_available,
        chat_visible,
        waiting_names,
        playback_waiting,
    }
}

async fn push_overlay(app: &AppHandle, view: &PartyStateView) {
    let Some(shell) = app.try_state::<PartyShell>() else {
        return;
    };
    let runtime = overlay_runtime(app, &shell, view).await;
    let host = app.state::<PlayerHost>();
    let _ = host.merge_controls(json!({ "party": overlay_party_value(view, &runtime) }));
}

async fn set_party_message_key(app: &AppHandle, key: &str, params: &[String]) {
    let Some(shell) = app.try_state::<PartyShell>() else {
        return;
    };
    let text = {
        let inner = shell.inner.lock().await;
        format_template(&label(&inner.controls_labels, key), params)
    };
    if text.is_empty() {
        return;
    }
    let mut inner = shell.inner.lock().await;
    inner.message = text;
    inner.message_token += 1;
}

async fn set_party_error(app: &AppHandle, code: &str) {
    let Some(shell) = app.try_state::<PartyShell>() else {
        return;
    };
    let text = {
        let inner = shell.inner.lock().await;
        error_label(code, &inner.controls_labels)
    };
    if text.is_empty() {
        return;
    }
    let mut inner = shell.inner.lock().await;
    inner.message = text;
    inner.message_token += 1;
}

async fn push_current_overlay(app: &AppHandle) {
    let Some(shell) = app.try_state::<PartyShell>() else {
        return;
    };
    let view = build_state_view(app, &shell).await;
    push_overlay(app, &view).await;
}

/// Starts the 250 ms desktop player sync loop (`PARTY_TICK`).
pub(crate) fn start_player_sync(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut interval =
            tokio::time::interval(std::time::Duration::from_millis(nuvio_party::PARTY_TICK_MS));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            player_sync_tick(&app).await;
        }
    });
}

fn set_player_party_synced(app: &AppHandle, synced: bool) {
    if let Some(host) = app.try_state::<PlayerHost>() {
        host.set_party_synced(app, synced);
    }
}

async fn player_sync_tick(app: &AppHandle) {
    let Some(shell) = app.try_state::<PartyShell>() else {
        return;
    };
    let Some(repository) = ({ shell.inner.lock().await.repository.clone() }) else {
        let cleared = {
            let mut inner = shell.inner.lock().await;
            let cleared = inner.player_sync.take().is_some();
            inner.player_party_synced = false;
            inner.player_can_control = false;
            cleared
        };
        if cleared {
            push_current_overlay(app).await;
        }
        set_player_party_synced(app, false);
        return;
    };
    let snapshot = repository.snapshot().await;
    let Some(party) = snapshot.state.party.clone() else {
        let cleared = {
            let mut inner = shell.inner.lock().await;
            let cleared = inner.player_sync.take().is_some();
            inner.player_party_synced = false;
            inner.player_can_control = false;
            if cleared {
                inner.panel_token += 1;
            }
            cleared
        };
        if cleared {
            push_current_overlay(app).await;
        }
        set_player_party_synced(app, false);
        return;
    };
    let host = app.state::<PlayerHost>();
    let Some((player_snapshot, initial_load_completed)) = host.party_snapshot() else {
        {
            let mut inner = shell.inner.lock().await;
            inner.player_sync = None;
            inner.player_party_synced = false;
            inner.player_can_control = false;
        }
        push_current_overlay(app).await;
        host.set_party_synced(app, false);
        return;
    };
    let player_media = host.party_current_media();
    let party_key = party.media.key();
    let player_key = player_media
        .as_ref()
        .map(PartyMedia::key)
        .unwrap_or_else(|| party_key.clone());
    let synced = player_media
        .as_ref()
        .is_some_and(|media| media.key() == party_key);
    if !synced {
        let status = if !initial_load_completed {
            PartyMemberStatus::Loading
        } else if player_snapshot.loading && !player_snapshot.ended {
            PartyMemberStatus::Buffering
        } else {
            PartyMemberStatus::Ready
        };
        let current = party.presence.get(&party.member_id);
        let stale = current.is_none_or(|presence| {
            presence.status != status || presence.media_key.as_deref() != Some(player_key.as_str())
        });
        if stale {
            let _ = repository
                .set_local_status(status, Some(player_key.clone()), None)
                .await;
        }
    }
    let mut sync_loop = {
        let mut inner = shell.inner.lock().await;
        let mut loop_state = inner
            .player_sync
            .take()
            .unwrap_or_else(|| PlayerSyncLoop::new(party_key.clone(), player_snapshot.is_playing()));
        if loop_state.party_key != party_key {
            loop_state.reset(party_key.clone(), player_snapshot.is_playing());
        }
        loop_state
    };
    let actions = if synced {
        let input = PlayerSyncInput {
            party: &party,
            playback: snapshot.playback.as_ref(),
            snapshot: PlayerSyncSnapshot {
                position_ms: player_snapshot.position_ms,
                duration_ms: player_snapshot.duration_ms,
                paused: player_snapshot.paused,
                loading: player_snapshot.loading,
                ended: player_snapshot.ended,
                speed: player_snapshot.speed,
            },
            now_ms: repository.now_ms(),
            mono_ms: unix_ms(),
            away_from_playback: false,
            error: false,
            is_scrubbing: false,
            initial_load_completed,
            party_key: &party_key,
        };
        sync_loop.tick(&input)
    } else {
        sync_loop.party_behind = false;
        sync_loop.party_behind_ms = None;
        sync_loop.should_play = player_snapshot.is_playing();
        Vec::new()
    };
    for action in &actions {
        match action {
            PlayerSyncAction::SetLocalStatus {
                status,
                media_key,
                behind_ms,
            } => {
                let _ = repository
                    .set_local_status(*status, Some(media_key.clone()), *behind_ms)
                    .await;
            }
            PlayerSyncAction::PublishPlayback {
                paused,
                position_ms,
                rate,
            } => {
                let _ = repository.publish_playback(*paused, *position_ms, *rate).await;
            }
            PlayerSyncAction::SeekTo(_) | PlayerSyncAction::SetPaused(_) | PlayerSyncAction::SetSpeed(_) => {
                host.party_apply_sync_action(action)
            }
            PlayerSyncAction::Message(message) => {
                let key = match message {
                    PlayerSyncMessage::CaughtUp => "caughtUp",
                    PlayerSyncMessage::HostOnlyLocked => "hostOnlyNote",
                };
                set_party_message_key(app, key, &[]).await;
            }
        }
    }
    if synced && party.is_host() && party.sharing {
        let stream = host.party_current_stream(&party_key);
        if stream != snapshot.shared_stream {
            repository.share_stream(stream).await;
        }
    }
    {
        let mut inner = shell.inner.lock().await;
        inner.player_party_synced = synced;
        inner.player_can_control = party.can_control();
        inner.player_sync = Some(sync_loop);
        if inner.notice.as_ref().is_some_and(|(_, at)| {
            unix_ms().saturating_sub(*at) > nuvio_party::PARTY_NOTICE_DURATION_MS as i64
        }) {
            inner.notice = None;
        }
    }
    host.set_party_synced(app, synced);
    push_current_overlay(app).await;
}

async fn build_state_view(app: &AppHandle, shell: &PartyShell) -> PartyStateView {
    let (
        configured,
        server_supported,
        signed_in_non_anonymous,
        custom_server,
        enabled,
        profile,
        chat_open,
        repository,
        companion,
    ) = {
        let inner = shell.inner.lock().await;
        (
            inner.configured,
            inner.server_supported,
            inner.signed_in_non_anonymous,
            inner.custom_server,
            inner.enabled,
            inner.profile.clone(),
            inner.chat_open,
            inner.repository.clone(),
            inner.companion.clone(),
        )
    };
    let _ = app;
    let repository_snapshot = match &repository {
        Some(repository) => Some(repository.snapshot().await),
        None => None::<PartyRepositorySnapshot>,
    };
    let companion_state = match &companion {
        Some(companion) => Some(companion.state().await),
        None => None,
    };
    let companion_active = companion_state.as_ref().is_some_and(|state| state.link.is_some());
    let chat = if companion_active {
        match &companion {
            Some(companion) => chat_view(&companion.chat().snapshot().await, true),
            None => PartyChatView::default(),
        }
    } else if let Some(repository) = &repository {
        let ready = repository_snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.state.party.is_some());
        chat_view(&repository.chat().snapshot().await, ready)
    } else {
        PartyChatView::default()
    };
    let available = configured && server_supported && enabled.unwrap_or(true);
    let can_use = available && signed_in_non_anonymous;
    PartyStateView {
        configured,
        server_supported,
        enabled,
        available,
        can_use,
        signed_in_non_anonymous,
        custom_server,
        busy: repository_snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.state.busy),
        party: repository_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.state.party.as_ref())
            .map(party_view),
        playback: repository_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.playback.as_ref())
            .and_then(|playback| serde_json::to_value(playback).ok()),
        shared_stream: repository_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.shared_stream.as_ref())
            .and_then(|stream| serde_json::to_value(stream).ok()),
        chat,
        chat_open,
        companion: companion_state
            .as_ref()
            .map(companion_view)
            .unwrap_or_else(|| PartyCompanionView {
                link: None,
                error: None,
            }),
        profile,
    }
}

async fn sync_from_auth_locked(
    app: &AppHandle,
    shell: &PartyShell,
    refresh_auth: bool,
) -> Result<PartyContext, String> {
    let ctx = read_context(app, shell, refresh_auth).await?;
    let server_supported = ctx
        .server
        .as_ref()
        .is_some_and(|server| server.supports_watch_party);
    let must_stop = !ctx.configured || !server_supported || !ctx.signed_in_non_anonymous;
    let (repo_to_stop, companion_to_stop, repo, companion) = {
        let mut inner = shell.inner.lock().await;
        inner.configured = ctx.configured;
        inner.server_supported = server_supported;
        inner.signed_in_non_anonymous = ctx.signed_in_non_anonymous;
        inner.custom_server = ctx.server.as_ref().is_some_and(|server| server.custom);
        inner.profile = ctx.profile.clone();
        if must_stop {
            inner.enabled = None;
            inner.chat_open = false;
            let repo = inner.repository.take();
            let companion = inner.companion.take();
            for task in inner.repo_tasks.drain(..) {
                task.abort();
            }
            for task in inner.companion_tasks.drain(..) {
                task.abort();
            }
            (repo, companion, None, None)
        } else {
            (None, None, inner.repository.clone(), inner.companion.clone())
        }
    };
    if let Some(repo) = repo_to_stop {
        repo.stop().await;
    }
    if let Some(companion) = companion_to_stop {
        companion.stop().await;
    }
    if let Some(repository) = repo {
        repository.set_server_supports_watch_party(server_supported);
        if let Some(token) = &ctx.token {
            repository.update_auth(Some(token.clone())).await;
        }
    }
    if let Some(companion) = companion
        && let Some(token) = &ctx.token
    {
        companion.update_auth(Some(token.clone())).await;
    }
    Ok(ctx)
}

pub(crate) async fn on_auth_changed(app: &AppHandle) {
    let Some(shell) = app.try_state::<PartyShell>() else {
        return;
    };
    if sync_from_auth_locked(app, &shell, false).await.is_ok() {
        emit_state_safe(app).await;
    }
}

async fn context_for_command(
    app: &AppHandle,
    shell: &PartyShell,
    refresh_auth: bool,
) -> Result<PartyContext, String> {
    sync_from_auth_locked(app, shell, refresh_auth).await
}

fn gate_error_for(ctx: &PartyContext, enabled: Option<bool>) -> Option<&'static str> {
    gate_error(
        ctx.configured,
        ctx.server
            .as_ref()
            .is_some_and(|server| server.supports_watch_party),
        enabled,
        ctx.signed_in_non_anonymous,
    )
}

fn preview_view(preview: nuvio_party::PartyPreview) -> PartyPreviewView {
    PartyPreviewView {
        media: preview
            .media
            .as_ref()
            .and_then(|media| serde_json::to_value(media).ok()),
        host: preview.host.as_ref().map(member_view),
        members: preview.members,
        max_members: preview.max_members,
        error: preview.error,
    }
}

async fn active_chat(shell: &PartyShell) -> Result<Option<Arc<PartyChatService>>, String> {
    let (companion, repository) = {
        let inner = shell.inner.lock().await;
        (inner.companion.clone(), inner.repository.clone())
    };
    if let Some(companion) = companion
        && companion.state().await.link.is_some()
    {
        return Ok(Some(companion.chat()));
    }
    if let Some(repository) = repository {
        return Ok(Some(repository.chat()));
    }
    Ok(None)
}

#[tauri::command]
pub async fn party_state(app: AppHandle, shell: State<'_, PartyShell>) -> Result<PartyStateView, String> {
    let _ = context_for_command(&app, &shell, false).await?;
    Ok(emit_and_return(&app, &shell).await)
}

#[tauri::command]
pub async fn party_set_controls_labels(
    app: AppHandle,
    shell: State<'_, PartyShell>,
    labels: BTreeMap<String, String>,
) -> Result<PartyStateView, String> {
    let labels: BTreeMap<String, String> = labels
        .into_iter()
        .take(200)
        .map(|(key, value)| (key.chars().take(80).collect(), value.chars().take(2000).collect()))
        .collect();
    shell.inner.lock().await.controls_labels = labels;
    Ok(emit_and_return(&app, &shell).await)
}

#[tauri::command]
pub async fn party_refresh_enabled(
    app: AppHandle,
    shell: State<'_, PartyShell>,
) -> Result<PartyStateView, String> {
    let ctx = context_for_command(&app, &shell, true).await?;
    if ctx.server.is_none() {
        return Ok(emit_and_return(&app, &shell).await);
    }
    if let Some(repository) = ensure_repository(&app, &shell, &ctx).await? {
        let enabled = repository.refresh_enabled().await;
        let mut inner = shell.inner.lock().await;
        if let Some(enabled) = enabled {
            inner.enabled = Some(enabled);
        }
    }
    Ok(emit_and_return(&app, &shell).await)
}

#[tauri::command]
pub async fn party_preview(
    app: AppHandle,
    shell: State<'_, PartyShell>,
    code: String,
) -> Result<PartyPreviewView, String> {
    let ctx = context_for_command(&app, &shell, true).await?;
    if !ctx.configured || ctx.server.is_none() {
        return Ok(PartyPreviewView {
            media: None,
            host: None,
            members: 0,
            max_members: 0,
            error: Some("network".into()),
        });
    }
    let Some(repository) = ensure_repository(&app, &shell, &ctx).await? else {
        return Ok(PartyPreviewView {
            media: None,
            host: None,
            members: 0,
            max_members: 0,
            error: Some("network".into()),
        });
    };
    Ok(preview_view(repository.preview(&code).await))
}

/// `PartyRepository.start`: the create/join request goes first, and only a valid reply replaces
/// the current party (`start_inner`) and the companion link (in the command), so a failed join
/// keeps both (media servers audit MSP-08). Without a party there is nothing to keep, and the
/// repository starts fresh as before.
async fn prepare_start(shell: &PartyShell) {
    let repository = { shell.inner.lock().await.repository.clone() };
    let in_party = match repository {
        Some(repository) => repository.snapshot().await.state.party.is_some(),
        None => false,
    };
    if !in_party {
        reset_repository(shell).await;
    }
}

async fn start_response(
    app: &AppHandle,
    shell: &PartyShell,
    start_repository: impl std::future::Future<Output = Option<PartyError>>,
) -> PartyCommandResponse {
    let error = start_repository.await.map(party_error_code);
    PartyCommandResponse {
        error: error.map(str::to_owned),
        state: emit_and_return(app, shell).await,
    }
}

#[tauri::command]
pub async fn party_create(
    app: AppHandle,
    shell: State<'_, PartyShell>,
    media: PartyMedia,
) -> Result<PartyCommandResponse, String> {
    let ctx = context_for_command(&app, &shell, true).await?;
    let enabled = shell.inner.lock().await.enabled;
    if let Some(error) = gate_error_for(&ctx, enabled) {
        return Ok(PartyCommandResponse {
            error: Some(error.to_owned()),
            state: emit_and_return(&app, &shell).await,
        });
    }
    prepare_start(&shell).await;
    let Some(repository) = ensure_repository(&app, &shell, &ctx).await? else {
        return Ok(PartyCommandResponse {
            error: Some("unavailable".into()),
            state: emit_and_return(&app, &shell).await,
        });
    };
    Ok(start_response(&app, &shell, async {
        let error = repository.create(media).await;
        if error.is_none() {
            stop_companion(&shell).await;
        }
        error
    })
    .await)
}

#[tauri::command]
pub async fn party_join(
    app: AppHandle,
    shell: State<'_, PartyShell>,
    code: String,
) -> Result<PartyCommandResponse, String> {
    let ctx = context_for_command(&app, &shell, true).await?;
    let enabled = shell.inner.lock().await.enabled;
    if let Some(error) = gate_error_for(&ctx, enabled) {
        return Ok(PartyCommandResponse {
            error: Some(error.to_owned()),
            state: emit_and_return(&app, &shell).await,
        });
    }
    prepare_start(&shell).await;
    let Some(repository) = ensure_repository(&app, &shell, &ctx).await? else {
        return Ok(PartyCommandResponse {
            error: Some("unavailable".into()),
            state: emit_and_return(&app, &shell).await,
        });
    };
    Ok(start_response(&app, &shell, async {
        let error = repository.join(&code).await;
        if error.is_none() {
            stop_companion(&shell).await;
        }
        error
    })
    .await)
}

#[tauri::command]
pub async fn party_leave(app: AppHandle, shell: State<'_, PartyShell>) -> Result<PartyStateView, String> {
    let repository = { shell.inner.lock().await.repository.clone() };
    if let Some(repository) = repository {
        repository.leave().await;
    }
    Ok(emit_and_return(&app, &shell).await)
}

#[tauri::command]
pub async fn party_end(app: AppHandle, shell: State<'_, PartyShell>) -> Result<PartyStateView, String> {
    let repository = { shell.inner.lock().await.repository.clone() };
    if let Some(repository) = repository {
        repository.end().await;
    }
    Ok(emit_and_return(&app, &shell).await)
}

#[tauri::command]
pub async fn party_remove_member(
    app: AppHandle,
    shell: State<'_, PartyShell>,
    member_id: String,
) -> Result<PartyStateView, String> {
    if let Some(repository) = { shell.inner.lock().await.repository.clone() } {
        repository.remove_member(&member_id).await;
    }
    Ok(emit_and_return(&app, &shell).await)
}

#[tauri::command]
pub async fn party_set_host_only(
    app: AppHandle,
    shell: State<'_, PartyShell>,
    enabled: bool,
) -> Result<PartyStateView, String> {
    if let Some(repository) = { shell.inner.lock().await.repository.clone() } {
        repository.set_host_only(enabled).await;
    }
    Ok(emit_and_return(&app, &shell).await)
}

#[tauri::command]
pub async fn party_set_sharing(
    app: AppHandle,
    shell: State<'_, PartyShell>,
    enabled: bool,
) -> Result<PartyStateView, String> {
    if let Some(repository) = { shell.inner.lock().await.repository.clone() } {
        repository.set_sharing(enabled).await;
    }
    Ok(emit_and_return(&app, &shell).await)
}

#[tauri::command]
pub async fn party_publish_playback(
    app: AppHandle,
    shell: State<'_, PartyShell>,
    paused: bool,
    position_ms: i64,
    rate: f32,
) -> Result<PartyStateView, String> {
    if let Some(repository) = { shell.inner.lock().await.repository.clone() } {
        repository.publish_playback(paused, position_ms, rate).await;
    }
    Ok(emit_and_return(&app, &shell).await)
}

#[tauri::command]
pub async fn party_publish_media(
    app: AppHandle,
    shell: State<'_, PartyShell>,
    media: PartyMedia,
    position_ms: i64,
) -> Result<PartyStateView, String> {
    if let Some(repository) = { shell.inner.lock().await.repository.clone() } {
        repository.publish_media(media, position_ms).await;
    }
    Ok(emit_and_return(&app, &shell).await)
}

#[tauri::command]
pub async fn party_set_local_status(
    app: AppHandle,
    shell: State<'_, PartyShell>,
    status: String,
    media_key: Option<String>,
    behind_ms: Option<i64>,
) -> Result<PartyStateView, String> {
    let status = parse_member_status(&status).ok_or("Invalid party status")?;
    if let Some(repository) = { shell.inner.lock().await.repository.clone() } {
        repository.set_local_status(status, media_key, behind_ms).await;
    }
    Ok(emit_and_return(&app, &shell).await)
}

#[tauri::command]
pub async fn party_chat_send(
    app: AppHandle,
    shell: State<'_, PartyShell>,
    text: String,
) -> Result<PartyStateView, String> {
    let chat = active_chat(&shell).await?.ok_or("No active watch party")?;
    chat.send(&text).await;
    Ok(emit_and_return(&app, &shell).await)
}

#[tauri::command]
pub async fn party_chat_retry(
    app: AppHandle,
    shell: State<'_, PartyShell>,
    key: String,
) -> Result<PartyStateView, String> {
    let chat = active_chat(&shell).await?.ok_or("No active watch party")?;
    chat.retry(&key).await;
    Ok(emit_and_return(&app, &shell).await)
}

#[tauri::command]
pub async fn party_chat_set_open(
    app: AppHandle,
    shell: State<'_, PartyShell>,
    open: bool,
) -> Result<PartyStateView, String> {
    shell.inner.lock().await.chat_open = open;
    if let Some(chat) = active_chat(&shell).await? {
        chat.set_open(open).await;
    }
    Ok(emit_and_return(&app, &shell).await)
}

#[tauri::command]
pub async fn party_chat_set_draft(
    app: AppHandle,
    shell: State<'_, PartyShell>,
    draft: String,
) -> Result<PartyStateView, String> {
    if let Some(chat) = active_chat(&shell).await? {
        chat.set_draft(draft).await;
    }
    Ok(emit_and_return(&app, &shell).await)
}

#[tauri::command]
pub async fn party_companion_start(
    app: AppHandle,
    shell: State<'_, PartyShell>,
) -> Result<PartyCommandResponse, String> {
    let ctx = context_for_command(&app, &shell, true).await?;
    let enabled = shell.inner.lock().await.enabled;
    if let Some(error) = gate_error_for(&ctx, enabled) {
        return Ok(PartyCommandResponse {
            error: Some(error.to_owned()),
            state: emit_and_return(&app, &shell).await,
        });
    }
    let Some(profile_index) = ctx.profile.as_ref().and_then(|profile| profile.profile_index) else {
        return Ok(PartyCommandResponse {
            error: Some("profile_required".into()),
            state: emit_and_return(&app, &shell).await,
        });
    };
    let server = ctx.server.clone();
    let Some(server) = server else {
        return Ok(PartyCommandResponse {
            error: Some("unavailable".into()),
            state: emit_and_return(&app, &shell).await,
        });
    };
    if let Some(repository) = { shell.inner.lock().await.repository.clone() }
        && repository.snapshot().await.state.party.is_some()
    {
        return Ok(PartyCommandResponse {
            error: Some("party_active".into()),
            state: emit_and_return(&app, &shell).await,
        });
    }
    stop_companion(&shell).await;
    let provider = shell.token_provider();
    let rpc = SupabasePartyRpc::new(
        &server.backend_url,
        &server.publishable_key,
        Arc::clone(&provider),
    )
    .map_err(|_| "Watch party transport unavailable".to_owned())?;
    let realtime = SupabasePartyRealtime::new(&server.backend_url, &server.publishable_key, provider)
        .map_err(|_| "Watch party transport unavailable".to_owned())?;
    let rpc: Arc<dyn PartyRpc> = Arc::new(rpc);
    let realtime: Arc<dyn PartyRealtime> = Arc::new(realtime);
    let companion = PartyCompanion::new(rpc, realtime, ctx.device_id, profile_index, Arc::new(unix_ms));
    let tasks = spawn_companion_tasks(&app, &companion);
    {
        let mut inner = shell.inner.lock().await;
        inner.companion = Some(Arc::clone(&companion));
        inner.companion_tasks = tasks;
    }
    let state = companion.start().await;
    if state.is_none() {
        stop_companion(&shell).await;
        return Ok(PartyCommandResponse {
            error: Some("network".into()),
            state: emit_and_return(&app, &shell).await,
        });
    }
    Ok(PartyCommandResponse {
        error: None,
        state: emit_and_return(&app, &shell).await,
    })
}

#[tauri::command]
pub async fn party_companion_leave(
    app: AppHandle,
    shell: State<'_, PartyShell>,
) -> Result<PartyStateView, String> {
    stop_companion(&shell).await;
    Ok(emit_and_return(&app, &shell).await)
}

/// `openPartyMedia`'s resume position (`MainAppContent.kt:1106-1108`): where the party is now by its
/// own clock, unless its playback is of another title.
#[tauri::command]
pub async fn party_expected_position(
    shell: State<'_, PartyShell>,
    media_key: String,
) -> Result<Option<i64>, String> {
    let Some(repository) = ({ shell.inner.lock().await.repository.clone() }) else {
        return Ok(None);
    };
    let playback = repository.snapshot().await.playback;
    Ok(party_position_of(
        playback.as_ref(),
        &media_key,
        repository.now_ms(),
    ))
}

fn party_position_of(playback: Option<&PartyPlayback>, media_key: &str, now_ms: i64) -> Option<i64> {
    playback
        .filter(|playback| playback.media_key.as_deref().is_none_or(|key| key == media_key))
        .map(|playback| PartySync::expected_position_ms(playback, now_ms, 0))
}

#[tauri::command]
pub fn party_invite_link(app: AppHandle, code: String) -> Result<String, String> {
    let normalized = normalize_party_code(&code);
    if !is_valid_party_code(&normalized) {
        return Ok(String::new());
    }
    let custom = app
        .state::<AuthShell>()
        .party_server()?
        .is_some_and(|server| server.custom);
    Ok(build_invite_link(&normalized, custom))
}

async fn handle_overlay_action(app: AppHandle, action: OverlayControl) {
    let Some(shell) = app.try_state::<PartyShell>() else {
        return;
    };
    match action {
        OverlayControl::ChatSend(text) => {
            if let Ok(Some(chat)) = active_chat(&shell).await {
                chat.send(&text).await;
                emit_state_safe(&app).await;
            }
        }
        OverlayControl::ChatRetry(key) => {
            if let Ok(Some(chat)) = active_chat(&shell).await {
                chat.retry(&key).await;
                emit_state_safe(&app).await;
            }
        }
        OverlayControl::ChatVisible(open) => {
            shell.inner.lock().await.chat_open = open;
            if let Ok(Some(chat)) = active_chat(&shell).await {
                chat.set_open(open).await;
            }
            emit_state_safe(&app).await;
        }
        OverlayControl::HostOnly(enabled) => {
            if let Some(repository) = { shell.inner.lock().await.repository.clone() } {
                repository.set_host_only(enabled).await;
                emit_state_safe(&app).await;
            }
        }
        OverlayControl::Sharing(enabled) => {
            if let Some(repository) = { shell.inner.lock().await.repository.clone() } {
                repository.set_sharing(enabled).await;
                emit_state_safe(&app).await;
            }
        }
        OverlayControl::Leave => {
            if let Some(repository) = { shell.inner.lock().await.repository.clone() } {
                repository.leave().await;
                emit_state_safe(&app).await;
            }
        }
        OverlayControl::End => {
            if let Some(repository) = { shell.inner.lock().await.repository.clone() } {
                repository.end().await;
                emit_state_safe(&app).await;
            }
        }
        OverlayControl::RemoveMember(member_id) => {
            if let Some(repository) = { shell.inner.lock().await.repository.clone() } {
                repository.remove_member(&member_id).await;
                emit_state_safe(&app).await;
            }
        }
        OverlayControl::CopyInvite => {
            let (party, custom) = {
                let inner = shell.inner.lock().await;
                let party = inner.repository.clone();
                let custom = inner.custom_server;
                (party, custom)
            };
            let invite = match party {
                Some(repository) => repository
                    .snapshot()
                    .await
                    .state
                    .party
                    .map(|party| build_invite_link(&party.code, custom)),
                None => None,
            };
            let _ = app.emit(
                EVENT_PARTY_OVERLAY,
                json!({
                    "event": "partyCopyInvite",
                    "value": 0,
                    "inviteLink": invite
                }),
            );
        }
        OverlayControl::Start => {
            let media = app.state::<PlayerHost>().party_current_media();
            let Some(media) = media else {
                set_party_error(&app, "profile_required").await;
                emit_state_safe(&app).await;
                return;
            };
            let shell = app.state::<PartyShell>();
            let _ = party_create(app.clone(), shell, media).await;
        }
        OverlayControl::Switch => {
            let host = app.state::<PlayerHost>();
            let Some(media) = host.party_current_media() else {
                return;
            };
            let Some((snapshot, _)) = host.party_snapshot() else {
                return;
            };
            if let Some(repository) = { shell.inner.lock().await.repository.clone() } {
                let current = repository.snapshot().await;
                let Some(party) = current.state.party else {
                    return;
                };
                if party.is_host() && party.can_control() {
                    let position_ms = snapshot.position_ms.max(0);
                    let _ = repository.publish_media(media, position_ms).await;
                    emit_state_safe(&app).await;
                }
            }
        }
        OverlayControl::CatchUp => {
            {
                let mut inner = shell.inner.lock().await;
                if let Some(sync) = inner.player_sync.as_mut() {
                    sync.catch_up();
                }
            }
            emit_state_safe(&app).await;
        }
        OverlayControl::Watch => {
            // `openPartyMedia`: the player leaves before the Streams screen of the party's title.
            app.state::<PlayerHost>().close(&app, "party-watch");
            let _ = app.emit(
                EVENT_PARTY_OVERLAY,
                json!({ "event": "partyWatch", "value": 0.0 }),
            );
        }
    }
}

pub(crate) fn handle_player_control_block(app: &AppHandle, name: &str, value: f64) -> bool {
    if !matches!(
        name,
        "toggle"
            | "keyboardToggle"
            | "seekBack"
            | "seekForward"
            | "keyboardSeekBack"
            | "keyboardSeekForward"
            | "scrubFinish"
            | "setPlaybackSpeed"
            | "speed"
    ) {
        return false;
    }
    let Some(shell) = app.try_state::<PartyShell>() else {
        return false;
    };
    let Ok(inner) = shell.inner.try_lock() else {
        return false;
    };
    if !inner.player_party_synced || inner.player_can_control {
        return false;
    }
    drop(inner);
    let app = app.clone();
    let name = name.to_owned();
    tauri::async_runtime::spawn(async move {
        let Some(shell) = app.try_state::<PartyShell>() else {
            return;
        };
        let host = app.state::<PlayerHost>();
        let Some((snapshot, _)) = host.party_snapshot() else {
            return;
        };
        if matches!(
            name.as_str(),
            "seekBack" | "keyboardSeekBack" | "seekForward" | "keyboardSeekForward" | "scrubFinish"
        ) {
            let Some(repository) = ({ shell.inner.lock().await.repository.clone() }) else {
                return;
            };
            let repo_snapshot = repository.snapshot().await;
            let Some(playback) = repo_snapshot.playback else {
                set_party_message_key(&app, "hostOnlyNote", &[]).await;
                emit_state_safe(&app).await;
                return;
            };
            let party_behind = {
                let inner = shell.inner.lock().await;
                inner.player_sync.as_ref().is_some_and(|sync| sync.party_behind)
            };
            let target = match name.as_str() {
                "scrubFinish" => value.round() as i64,
                "seekBack" | "keyboardSeekBack" => (snapshot.position_ms - 10_000).max(0),
                _ => snapshot.position_ms + 10_000,
            };
            let party_position =
                PartySync::expected_position_ms(&playback, repository.now_ms(), snapshot.duration_ms);
            match PartySync::own_seek(target, party_position, party_behind) {
                OwnSeek::Behind { position_ms } => {
                    if let Some(sync) = shell.inner.lock().await.player_sync.as_mut() {
                        sync.party_behind = true;
                        sync.party_behind_ms = None;
                    }
                    host.party_apply_sync_action(&PlayerSyncAction::SeekTo(position_ms));
                }
                OwnSeek::CatchUp => {
                    if let Some(sync) = shell.inner.lock().await.player_sync.as_mut() {
                        sync.catch_up();
                    }
                }
                OwnSeek::Blocked => {
                    set_party_message_key(&app, "hostOnlyNote", &[]).await;
                    emit_state_safe(&app).await;
                }
            }
            return;
        }
        let mut handled_toggle = false;
        if matches!(name.as_str(), "toggle" | "keyboardToggle") {
            let mut inner = shell.inner.lock().await;
            let Some(sync) = inner.player_sync.as_mut() else {
                return;
            };
            if sync.should_play {
                let actions = sync.pause_for_behind();
                drop(inner);
                for action in &actions {
                    host.party_apply_sync_action(action);
                }
                handled_toggle = true;
            } else if sync.party_behind {
                sync.should_play = true;
                drop(inner);
                host.party_apply_sync_action(&PlayerSyncAction::SetPaused(false));
                handled_toggle = true;
            }
        }
        if !handled_toggle {
            set_party_message_key(&app, "hostOnlyNote", &[]).await;
            emit_state_safe(&app).await;
        }
    });
    true
}

/// Called from `player_host::handle_control`; returns true when the event belongs to Party.
pub(crate) fn handle_overlay_control(app: &AppHandle, name: &str, value: f64) -> bool {
    let Some(action) = parse_overlay_control(name) else {
        return false;
    };
    let action = match action {
        OverlayControl::ChatVisible(_) => OverlayControl::ChatVisible(value >= 0.5),
        OverlayControl::HostOnly(_) => OverlayControl::HostOnly(value >= 0.5),
        OverlayControl::Sharing(_) => OverlayControl::Sharing(value >= 0.5),
        other => other,
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        handle_overlay_action(app, action).await;
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// KEY-02: a party title opens where the party is, never at another title's position.
    #[test]
    fn a_party_title_opens_at_the_party_position() {
        let playback = PartyPlayback {
            position_ms: 60_000,
            rate: 1.0,
            at: 1_000,
            media_key: Some("series|tmdb:1|1|2".into()),
            ..Default::default()
        };
        assert_eq!(
            party_position_of(Some(&playback), "series|tmdb:1|1|2", 6_000),
            Some(65_000)
        );
        assert_eq!(
            party_position_of(Some(&playback), "series|tmdb:1|1|3", 6_000),
            None
        );
        let unnamed = PartyPlayback {
            media_key: None,
            ..playback
        };
        assert_eq!(
            party_position_of(Some(&unnamed), "movie|tmdb:9||", 1_000),
            Some(60_000)
        );
        assert_eq!(party_position_of(None, "movie|tmdb:9||", 1_000), None);
    }

    /// Answers `watch_party_create` with a party and every join with `party_not_found`.
    struct OnePartyRpc;

    impl PartyRpc for OnePartyRpc {
        fn rpc<'a>(
            &'a self,
            function: &'a str,
            _params: Value,
        ) -> Pin<Box<dyn Future<Output = Result<Value, nuvio_party::PartyTransportError>> + Send + 'a>>
        {
            Box::pin(async move {
                match function {
                    "watch_party_create" => Ok(json!({
                        "party": {
                            "id": "p1",
                            "code": "ABCDEF",
                            "host_member_id": "m1",
                            "media": { "type": "movie", "meta_id": "tt1", "meta_type": "movie" }
                        },
                        "members": [{ "id": "m1", "display_name": "Host" }],
                        "member_id": "m1",
                        "server_time_ms": 1
                    })),
                    "watch_party_join" => Ok(json!({ "error": "party_not_found" })),
                    _ => Err(nuvio_party::PartyTransportError::Network),
                }
            })
        }
    }

    struct OfflineRealtime;

    impl PartyRealtime for OfflineRealtime {
        fn open<'a>(
            &'a self,
            _party_id: &'a str,
            _member_id: &'a str,
            _presence_enabled: bool,
        ) -> Pin<
            Box<
                dyn Future<
                        Output = Result<nuvio_party::PartyRealtimeHandle, nuvio_party::PartyTransportError>,
                    > + Send
                    + 'a,
            >,
        > {
            Box::pin(async { Err(nuvio_party::PartyTransportError::Network) })
        }
    }

    fn offline_repository() -> Arc<PartyRepository> {
        PartyRepository::new(
            Arc::new(OnePartyRpc),
            Arc::new(OfflineRealtime),
            PartyRepositoryConfig {
                device_id: "device-fixture".into(),
                identity: build_identity("device-fixture", None),
                signed_in_non_anonymous: true,
                server_supports_watch_party: true,
                timings: PartyTimings::default(),
            },
        )
    }

    /// Media servers audit MSP-08: create/join keeps the current party's repository, so a join
    /// that fails leaves the user in the party they were in (`PartyRepository.start`).
    #[tokio::test]
    async fn a_failed_join_keeps_the_current_party() {
        let shell = PartyShell::default();
        let repository = offline_repository();
        assert_eq!(repository.create(media_fixture()).await, None);
        shell.inner.lock().await.repository = Some(Arc::clone(&repository));
        prepare_start(&shell).await;
        let kept = shell
            .inner
            .lock()
            .await
            .repository
            .clone()
            .expect("repository kept");
        assert!(Arc::ptr_eq(&kept, &repository));
        assert_eq!(kept.join("WRONG1").await, Some(PartyError::NotFound));
        let party = kept.snapshot().await.state.party.expect("still in the party");
        assert_eq!(party.code, "ABCDEF");

        // Without a party there is nothing to keep: the repository starts fresh.
        let idle = PartyShell::default();
        idle.inner.lock().await.repository = Some(offline_repository());
        prepare_start(&idle).await;
        assert!(idle.inner.lock().await.repository.is_none());
    }

    fn media_fixture() -> PartyMedia {
        PartyMedia {
            kind: "movie".into(),
            meta_id: "tt1".into(),
            meta_type: "movie".into(),
            ..Default::default()
        }
    }

    #[test]
    fn overlay_controls_parse_static_dynamic_and_encoded_chat() {
        assert_eq!(parse_overlay_control("partyStart"), Some(OverlayControl::Start));
        assert_eq!(parse_overlay_control("partyLeave"), Some(OverlayControl::Leave));
        assert_eq!(
            parse_overlay_control("partyChatVisible"),
            Some(OverlayControl::ChatVisible(false))
        );
        assert_eq!(
            parse_overlay_control("partyHostOnly"),
            Some(OverlayControl::HostOnly(false))
        );
        assert_eq!(
            parse_overlay_control("partySharing"),
            Some(OverlayControl::Sharing(false))
        );
        assert_eq!(
            parse_overlay_control("partyChatRetry:id:4"),
            Some(OverlayControl::ChatRetry("id:4".into()))
        );
        assert_eq!(
            parse_overlay_control("partyRemoveMember:m2"),
            Some(OverlayControl::RemoveMember("m2".into()))
        );
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("olá party");
        assert_eq!(
            parse_overlay_control(&format!("partyChatSend:{encoded}")),
            Some(OverlayControl::ChatSend("olá party".into()))
        );
        assert_eq!(parse_overlay_control("partyChatSend:@@"), None);
        assert_eq!(parse_overlay_control("partyChatSend:"), None);
        assert_eq!(parse_overlay_control("partyChatRetry:"), None);
        assert_eq!(parse_overlay_control("unknownPartyEvent"), None);
    }

    #[test]
    fn gates_and_identity_match_capability_and_profile_rules() {
        assert_eq!(gate_error(false, false, None, false), Some("unavailable"));
        assert_eq!(gate_error(true, false, None, true), Some("unavailable"));
        assert_eq!(gate_error(true, true, Some(false), true), Some("unavailable"));
        assert_eq!(
            gate_error(true, true, Some(true), false),
            Some("sign_in_required")
        );
        assert_eq!(gate_error(true, true, Some(true), true), None);

        let profile = PartyProfileView {
            profile_index: Some(2),
            display_name: "  Aju  ".into(),
            avatar_url: Some("https://example.invalid/avatar.png".into()),
            avatar_id: None,
            avatar_color: Some("#48B461".into()),
        };
        let identity = build_identity("device-fixture", Some(&profile));
        assert_eq!(identity.device_id, "device-fixture");
        assert_eq!(identity.display_name, "Aju");
        assert_eq!(identity.profile_index, Some(2));
        assert_eq!(identity.avatar_color.as_deref(), Some("#48B461"));
        let default_identity = build_identity("device-fixture", None);
        assert_eq!(default_identity.display_name, "Nuvio");
        assert_eq!(default_identity.profile_index, None);
    }

    #[test]
    fn error_status_and_event_codes_map_to_bridge_strings() {
        assert_eq!(party_error_code(PartyError::NotFound), "party_not_found");
        assert_eq!(party_error_code(PartyError::Full), "party_full");
        assert_eq!(party_error_code(PartyError::Removed), "removed");
        assert_eq!(party_error_code(PartyError::Ended), "party_ended");
        assert_eq!(party_error_code(PartyError::RateLimited), "rate_limited");
        assert_eq!(party_error_code(PartyError::SignInRequired), "sign_in_required");
        assert_eq!(party_error_code(PartyError::Unavailable), "unavailable");
        assert_eq!(party_error_code(PartyError::Network), "network");
        assert_eq!(
            parse_member_status("buffering"),
            Some(PartyMemberStatus::Buffering)
        );
        assert_eq!(parse_member_status("ready"), Some(PartyMemberStatus::Ready));
        assert_eq!(parse_member_status("nope"), None);
        assert_eq!(chat_status_code(PartyChatStatus::Sending), "sending");
        assert_eq!(chat_status_code(PartyChatStatus::Failed), "failed");
        let event = event_view(&PartyEvent::MemberJoined("B".into()));
        assert_eq!(event.kind, "member_joined");
        assert_eq!(event.member_name.as_deref(), Some("B"));
        let notice = notice_view(&PartyNotice {
            name: "B".into(),
            action: nuvio_party::PartyAction::Paused,
            position_ms: 42,
            rate: 1.0,
        });
        assert_eq!(notice.action, "paused");
        assert_eq!(notice.position_ms, 42);
    }

    #[test]
    fn state_view_and_overlay_payload_keep_privacy_safe_ui_fields() {
        let member = nuvio_party::PartyMember {
            id: "m1".into(),
            display_name: "Host".into(),
            avatar_url: None,
            avatar_color: Some("#48B461".into()),
        };
        let party = ActiveParty {
            id: "p1".into(),
            code: "ABC234".into(),
            member_id: "m1".into(),
            host_member_id: Some("m1".into()),
            members: vec![member],
            presence: BTreeMap::from([(
                "m1".into(),
                nuvio_party::PartyPresence {
                    member_id: "m1".into(),
                    status: PartyMemberStatus::Ready,
                    media_key: Some("movie|tt1||".into()),
                    behind_ms: None,
                },
            )]),
            media: PartyMedia {
                kind: "movie".into(),
                meta_id: "tt1".into(),
                meta_type: "movie".into(),
                title: "Synthetic".into(),
                ..Default::default()
            },
            max_members: 3,
            connected: true,
            host_only: false,
            sharing: true,
        };
        let chat = PartyChatSnapshot {
            messages: vec![PartyChatMessage {
                key: "id:1".into(),
                id: Some(1),
                member_id: "m2".into(),
                name: "Guest".into(),
                avatar_url: None,
                avatar_color: None,
                body: "hello".into(),
                sent_at: 10,
                mine: false,
                client_id: None,
                status: PartyChatStatus::Sent,
            }],
            unread: 2,
            draft: String::new(),
        };
        let view = PartyStateView {
            configured: true,
            server_supported: true,
            enabled: Some(true),
            available: true,
            can_use: true,
            signed_in_non_anonymous: true,
            custom_server: false,
            busy: false,
            party: Some(party_view(&party)),
            playback: None,
            shared_stream: None,
            chat: chat_view(&chat, true),
            chat_open: false,
            companion: PartyCompanionView {
                link: None,
                error: None,
            },
            profile: Some(PartyProfileView {
                profile_index: Some(1),
                display_name: "Host".into(),
                avatar_url: None,
                avatar_id: None,
                avatar_color: Some("#48B461".into()),
            }),
        };
        assert_eq!(view.party.as_ref().unwrap().code, "ABC234");
        assert!(view.chat.messages[0].starts_group);
        let labels = BTreeMap::from([
            ("seats".to_owned(), "%1$d of %2$d seats".to_owned()),
            ("tabParty".to_owned(), "Party".to_owned()),
            ("you".to_owned(), "You".to_owned()),
        ]);
        let runtime = OverlayRuntime {
            labels,
            chat_visible: true,
            ..OverlayRuntime::default()
        };
        let overlay = overlay_party_value(&view, &runtime);
        assert_eq!(overlay["available"], true);
        assert_eq!(overlay["active"], true);
        assert_eq!(overlay["isHost"], true);
        assert_eq!(overlay["members"][0]["name"], "Host (You)");
        assert_eq!(overlay["members"][0]["presence"], "watching");
        assert_eq!(overlay["members"][0]["initial"], "H");
        assert_eq!(overlay["seatsLabel"], "1 of 3 seats");
        assert_eq!(overlay["labels"]["tabParty"], "Party");
        assert_eq!(overlay["chat"]["ready"], true);
        assert_eq!(overlay["chat"]["unread"], 2);
        assert_eq!(overlay["chat"]["messages"][0]["body"], "hello");
        let serialized = serde_json::to_value(&view).unwrap();
        assert!(serialized.get("maxMembers").is_none());
        assert!(serialized["party"].get("code").is_some());
        assert!(serialized["party"].get("memberId").is_some());
        assert!(serialized["chat"].get("messages").is_some());
        // No device id, token or backend URL is exposed in the UI state shape.
        let text = serialized.to_string();
        assert!(!text.contains("device-fixture"));
        assert!(!text.contains("token"));
        assert!(!text.contains("http"));
    }

    struct MockSigner {
        result: Option<String>,
        calls: StdMutex<Vec<(String, String, u64)>>,
    }

    impl AvatarUrlSigner for MockSigner {
        fn signed_avatar_url<'a>(
            &'a self,
            bucket: &'a str,
            path: &'a str,
            expires_in_secs: u64,
        ) -> Pin<Box<dyn Future<Output = Option<String>> + Send + 'a>> {
            Box::pin(async move {
                self.calls
                    .lock()
                    .unwrap()
                    .push((bucket.to_owned(), path.to_owned(), expires_in_secs));
                self.result.clone()
            })
        }
    }

    #[tokio::test]
    async fn shareable_avatar_url_matches_upstream_three_branches() {
        let backend = "https://backend.invalid";
        let catalog = AvatarCatalogSnapshot {
            standard: BTreeMap::from([
                ("fox".into(), "fox.png".into()),
                ("absolute".into(), "https://cdn.example.invalid/a.png".into()),
                ("empty".into(), "  ".into()),
            ]),
            member: BTreeMap::from([("supporter".into(), "member/fox.png".into())]),
        };
        let signer = MockSigner {
            result: Some("https://signed.example.invalid/avatar".into()),
            calls: StdMutex::default(),
        };

        // (a1) profile avatarUrl under the backend storage prefix is kept as-is.
        let storage_url = format!("{backend}/storage/v1/object/public/avatars/custom.png");
        assert_eq!(
            shareable_avatar_url(backend, Some(&storage_url), Some("fox"), &catalog, &signer,)
                .await
                .as_deref(),
            Some(storage_url.as_str())
        );
        // (a2) normalized external URL is dropped (no catalog fallback).
        assert_eq!(
            shareable_avatar_url(
                backend,
                Some("https://outside.example.invalid/avatar.png"),
                Some("fox"),
                &catalog,
                &signer,
            )
            .await,
            None
        );
        assert!(signer.calls.lock().unwrap().is_empty());

        // (b) invalid/absent avatarUrl falls back to the standard catalog storage URL.
        assert_eq!(
            shareable_avatar_url(backend, Some("not a url"), Some("fox"), &catalog, &signer,)
                .await
                .as_deref(),
            Some(format!("{backend}/storage/v1/object/public/avatars/fox.png").as_str())
        );
        assert_eq!(
            shareable_avatar_url(backend, None, Some("absolute"), &catalog, &signer)
                .await
                .as_deref(),
            Some("https://cdn.example.invalid/a.png")
        );
        assert_eq!(
            shareable_avatar_url(backend, None, Some("empty"), &catalog, &signer).await,
            None
        );
        assert_eq!(
            shareable_avatar_url(backend, None, Some("missing"), &catalog, &signer).await,
            None
        );
        assert_eq!(
            shareable_avatar_url(backend, None, None, &catalog, &signer).await,
            None
        );
        assert!(signer.calls.lock().unwrap().is_empty());

        // (c) supporter avatar uses the signed URL trait (1 day, member bucket).
        assert_eq!(
            shareable_avatar_url(backend, None, Some("supporter"), &catalog, &signer)
                .await
                .as_deref(),
            Some("https://signed.example.invalid/avatar")
        );
        {
            let calls = signer.calls.lock().unwrap();
            assert_eq!(
                calls.as_slice(),
                &[(
                    "membership-profile-avatars".to_owned(),
                    "member/fox.png".to_owned(),
                    86_400
                )]
            );
        }
        let failing_signer = MockSigner {
            result: None,
            calls: StdMutex::default(),
        };
        assert_eq!(
            shareable_avatar_url(backend, None, Some("supporter"), &catalog, &failing_signer,).await,
            None
        );
        assert_eq!(failing_signer.calls.lock().unwrap().len(), 1);
    }
}
