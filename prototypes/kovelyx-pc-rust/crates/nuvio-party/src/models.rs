//! `PartyModels.kt` / `PartyChat.kt` wire and app models.

use std::collections::{BTreeMap, BTreeSet};

use nuvio_core::StreamBadge;
use serde::{Deserialize, Serialize};

use crate::PartyChatMessage;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PartySource {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub info_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_idx: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binge_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub addon_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PartyMedia {
    #[serde(rename = "type")]
    pub kind: String,
    pub meta_id: String,
    pub meta_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub season: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode: Option<i32>,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poster: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<PartySource>,
}

impl PartyMedia {
    /// `PartyMedia.key`.
    pub fn key(&self) -> String {
        party_media_key(&self.meta_type, &self.meta_id, self.season, self.episode)
    }
}

/// `partyMediaKey`: lowercased meta type, id, season, episode joined by `|`.
pub fn party_media_key(meta_type: &str, meta_id: &str, season: Option<i32>, episode: Option<i32>) -> String {
    [
        meta_type.to_lowercase(),
        meta_id.to_owned(),
        season.map(|value| value.to_string()).unwrap_or_default(),
        episode.map(|value| value.to_string()).unwrap_or_default(),
    ]
    .join("|")
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PartyStream {
    pub media_key: String,
    pub url: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub response_headers: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub addon_name: String,
    pub addon_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub addon_logo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binge_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_type: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub badges: Vec<StreamBadge>,
    /// Guests need the host's ClearKey pairs to play the same stream (secret; never log).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear_keys: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PartyPlayback {
    pub seq: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member_id: Option<String>,
    pub paused: bool,
    pub position_ms: i64,
    pub rate: f32,
    pub at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_key: Option<String>,
    pub waiting: bool,
}

impl Default for PartyPlayback {
    fn default() -> Self {
        Self {
            seq: 0,
            member_id: None,
            paused: false,
            position_ms: 0,
            rate: 1.0,
            at: 0,
            media_key: None,
            waiting: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PartyMember {
    pub id: String,
    pub display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_color: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PartyPreview {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media: Option<PartyMedia>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<PartyMember>,
    pub members: i32,
    pub max_members: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl PartyPreview {
    /// `PartyPreview.isFull`: `maxMembers in 1..members`.
    pub fn is_full(&self) -> bool {
        self.max_members >= 1 && self.members >= self.max_members
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PartyMemberStatus {
    #[default]
    Browsing,
    Loading,
    Buffering,
    Ready,
    Behind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PartyPresence {
    pub member_id: String,
    pub status: PartyMemberStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behind_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PartyInfo {
    pub id: String,
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_member_id: Option<String>,
    pub host_only: bool,
    pub media: PartyMedia,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playback: Option<PartyPlayback>,
    pub max_members: i32,
}

impl Default for PartyInfo {
    fn default() -> Self {
        Self {
            id: String::new(),
            code: String::new(),
            host_member_id: None,
            host_only: false,
            media: PartyMedia::default(),
            playback: None,
            max_members: 3,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PartySnapshot {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub party: Option<PartyInfo>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<PartyMember>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_time_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PartyChatPayload {
    pub id: i64,
    pub member_id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_color: Option<String>,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    pub sent_at: i64,
    pub mine: bool,
}

impl PartyChatPayload {
    /// `PartyChatPayload.toMessage` (`PartyChat.kt:212-223`).
    pub fn to_message(&self, own_member_ids: &BTreeSet<String>) -> PartyChatMessage {
        PartyChatMessage {
            key: format!("id:{}", self.id),
            id: Some(self.id),
            member_id: self.member_id.clone(),
            name: self.name.clone(),
            avatar_url: self.avatar_url.clone(),
            avatar_color: self.avatar_color.clone(),
            body: self.body.clone(),
            sent_at: self.sent_at,
            mine: self.mine || own_member_ids.contains(&self.member_id),
            client_id: self.client_id.clone(),
            status: crate::PartyChatStatus::Sent,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PartyChatSendResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<PartyChatPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PartyChatHistory {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<PartyChatPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartyError {
    NotFound,
    Full,
    Removed,
    Ended,
    RateLimited,
    SignInRequired,
    Unavailable,
    Network,
}

/// `partyErrorOf` (`PartyModels.kt:195-204`); `SignInRequired` is client-side only.
pub fn party_error_of(code: Option<&str>) -> Option<PartyError> {
    let code = code?;
    Some(match code {
        "party_not_found" => PartyError::NotFound,
        "party_full" => PartyError::Full,
        "removed" | "not_member" => PartyError::Removed,
        "party_ended" => PartyError::Ended,
        "rate_limited" => PartyError::RateLimited,
        "unavailable" => PartyError::Unavailable,
        _ => PartyError::Network,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveParty {
    pub id: String,
    pub code: String,
    pub member_id: String,
    pub host_member_id: Option<String>,
    pub members: Vec<PartyMember>,
    pub presence: BTreeMap<String, PartyPresence>,
    pub media: PartyMedia,
    pub max_members: i32,
    pub connected: bool,
    pub host_only: bool,
    pub sharing: bool,
}

impl ActiveParty {
    pub fn is_host(&self) -> bool {
        self.host_member_id.as_deref() == Some(self.member_id.as_str())
    }

    pub fn can_control(&self) -> bool {
        !self.host_only || self.is_host()
    }

    pub fn member(&self, id: Option<&str>) -> Option<&PartyMember> {
        id.and_then(|id| self.members.iter().find(|member| member.id == id))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartyUiState {
    pub party: Option<ActiveParty>,
    pub busy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartyEvent {
    MemberJoined(String),
    MemberLeft(String),
    Removed,
    Ended,
    MediaChanged(Box<PartyMedia>),
    ControlChanged(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartyAction {
    Paused,
    Resumed,
    Seeked,
    Speed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PartyNotice {
    pub name: String,
    pub action: PartyAction,
    pub position_ms: i64,
    pub rate: f32,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn party_error_codes_map_like_upstream() {
        assert_eq!(party_error_of(None), None);
        assert_eq!(
            party_error_of(Some("party_not_found")),
            Some(PartyError::NotFound)
        );
        assert_eq!(party_error_of(Some("party_full")), Some(PartyError::Full));
        assert_eq!(party_error_of(Some("removed")), Some(PartyError::Removed));
        assert_eq!(party_error_of(Some("not_member")), Some(PartyError::Removed));
        assert_eq!(party_error_of(Some("party_ended")), Some(PartyError::Ended));
        assert_eq!(
            party_error_of(Some("rate_limited")),
            Some(PartyError::RateLimited)
        );
        assert_eq!(party_error_of(Some("unavailable")), Some(PartyError::Unavailable));
        assert_eq!(party_error_of(Some("something_else")), Some(PartyError::Network));
    }

    #[test]
    fn playback_wire_uses_upstream_field_names_and_defaults() {
        let playback: PartyPlayback =
            serde_json::from_str(r#"{"seq":7,"member_id":"m","paused":true,"position_ms":1234,"at":999}"#)
                .unwrap();
        assert_eq!(playback.seq, 7);
        assert_eq!(playback.member_id.as_deref(), Some("m"));
        assert!(playback.paused);
        assert_eq!(playback.position_ms, 1_234);
        assert_eq!(playback.rate, 1.0);
        assert_eq!(playback.at, 999);
        assert!(!playback.waiting);
        let json = serde_json::to_value(&playback).unwrap();
        for key in [
            "seq",
            "member_id",
            "paused",
            "position_ms",
            "rate",
            "at",
            "waiting",
        ] {
            assert!(json.get(key).is_some(), "missing {key}");
        }
        let roundtrip: PartyPlayback = serde_json::from_value(json).unwrap();
        assert_eq!(roundtrip, playback);
    }

    #[test]
    fn media_wire_uses_type_key_and_source_fields() {
        let media = PartyMedia {
            kind: "series".into(),
            meta_id: "tt1".into(),
            meta_type: "series".into(),
            video_id: Some("tt1:1:2".into()),
            season: Some(1),
            episode: Some(2),
            title: "Show".into(),
            source: Some(PartySource {
                info_hash: Some("abc".into()),
                file_idx: Some(1),
                filename: Some("ep.mkv".into()),
                video_size: Some(10),
                binge_group: Some("group".into()),
                addon_id: Some("addon".into()),
                name: Some("TB".into()),
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(&media).unwrap();
        assert_eq!(json["type"], "series");
        assert_eq!(json["meta_id"], "tt1");
        assert_eq!(json["meta_type"], "series");
        assert_eq!(json["source"]["info_hash"], "abc");
        assert_eq!(json["source"]["file_idx"], 1);
        assert_eq!(json["source"]["video_size"], 10);
        assert_eq!(json["source"]["binge_group"], "group");
        assert_eq!(json["source"]["addon_id"], "addon");
        let decoded: PartyMedia = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, media);
    }

    #[test]
    fn chat_payload_marks_own_member_id_as_mine_and_defaults_sent() {
        let payload: PartyChatPayload =
            serde_json::from_str(r#"{"id":4,"member_id":"a","name":"A","body":"hi"}"#).unwrap();
        assert_eq!(payload.sent_at, 0);
        assert!(!payload.mine);
        let own = BTreeSet::from(["a".to_owned()]);
        let message = payload.to_message(&own);
        assert!(message.mine);
        assert_eq!(message.key, "id:4");
        assert_eq!(message.status, crate::PartyChatStatus::Sent);
        let result: PartyChatSendResult =
            serde_json::from_str(r#"{"message":{"id":4,"member_id":"a","body":"hi"}}"#).unwrap();
        assert_eq!(result.message.unwrap().id, 4);
    }
}
