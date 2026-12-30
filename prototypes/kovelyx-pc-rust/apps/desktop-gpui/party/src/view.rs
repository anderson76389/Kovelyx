//! `party.rs` tells what it shows as JSON. These are the parts the native pages draw.
use nuvio_party::{PartyMedia, PartyStream};
use serde::Deserialize;
use std::collections::BTreeMap;

/// `PartyStateView`.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct State {
    /// The account's server has parties, and they are not turned off.
    pub available: bool,
    /// And who is signed in may join one.
    pub can_use: bool,
    pub busy: bool,
    pub party: Option<Party>,
    /// The host's own stream, while it is shared.
    pub shared_stream: Option<PartyStream>,
    pub chat: Chat,
    pub companion: Companion,
    pub profile: Option<Person>,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Party {
    pub id: String,
    pub code: String,
    pub member_id: String,
    pub host_member_id: Option<String>,
    pub members: Vec<Person>,
    pub presence: BTreeMap<String, Presence>,
    pub media: PartyMedia,
    pub media_key: String,
    pub max_members: usize,
    pub connected: bool,
    pub host_only: bool,
    pub sharing: bool,
    pub is_host: bool,
    pub can_control: bool,
}
impl Party {
    pub fn host(&self) -> Option<&Person> {
        let host = self.host_member_id.as_deref()?;
        self.members.iter().find(|member| member.id == host)
    }
    /// Somebody else has the room's title open.
    pub fn others_watch(&self) -> bool {
        self.presence.iter().any(|(id, there)| {
            *id != self.member_id
                && there.media_key.as_ref() == Some(&self.media_key)
                && there.status != "browsing"
        })
    }
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Person {
    pub id: String,
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub avatar_color: Option<String>,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Presence {
    pub status: String,
    pub media_key: Option<String>,
    pub behind_ms: Option<i64>,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Chat {
    pub unread: usize,
    pub draft: String,
    pub messages: Vec<Message>,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Message {
    pub key: String,
    pub name: String,
    pub avatar_url: Option<String>,
    pub avatar_color: Option<String>,
    pub body: String,
    pub sent_at: i64,
    pub mine: bool,
    /// `sent`, `sending` or `failed`.
    pub status: String,
    pub starts_group: bool,
    pub ends_group: bool,
    pub show_time: bool,
}

/// `PartyCompanionView`: the chat of a party the same profile watches on another device.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Companion {
    pub link: Option<Link>,
    /// `seat_left` or `ended`.
    pub error: Option<String>,
}
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Link {
    pub member_id: String,
    pub members: Vec<Person>,
    pub media: PartyMedia,
    pub reconnecting: bool,
}

/// `PartyPreviewView`.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Preview {
    pub media: Option<PartyMedia>,
    pub host: Option<Person>,
    pub members: usize,
    pub max_members: usize,
    pub error: Option<String>,
}

/// `PartyEventView`.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Happened {
    pub kind: String,
    pub member_name: Option<String>,
    pub host_only: Option<bool>,
    pub media_title: Option<String>,
}

/// `PartyNoticeView`: what somebody else did to the playback.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Notice {
    pub name: String,
    pub action: String,
    pub position_ms: i64,
    pub rate: f32,
}

/// `window.playerControls.party`: what the player shows, with its texts.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Panel {
    pub available: bool,
    pub active: bool,
    /// The room's own title plays here.
    pub synced: bool,
    pub busy: bool,
    pub start_note: String,
    pub profile: Member,
    pub code: String,
    pub connected: bool,
    pub is_host: bool,
    pub host_only: bool,
    pub sharing: bool,
    pub share_note: String,
    pub can_end: bool,
    pub seats_label: String,
    pub max_members: usize,
    pub members: Vec<Member>,
    pub behind_title: String,
    pub now_watching: String,
    pub switch_label: String,
    pub switch_message: String,
    pub pill_message: String,
    pub pill_pinned: bool,
    pub message: String,
    pub message_token: u64,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub image_url: String,
    pub color: String,
    pub is_host: bool,
    pub status: String,
    /// `watching`, `busy`, `away` or `offline`.
    pub presence: String,
    pub can_remove: bool,
    pub remove_title: String,
}
