//! `PartyChat.kt` / `PartyChatContent.kt`: pure chat merge, dedupe and row grouping.

use std::collections::BTreeMap;

use crate::models::{PartyChatPayload, PartyMember};

pub const PARTY_CHAT_MAX_LENGTH: usize = 500;
pub const PARTY_CHAT_HISTORY_LIMIT: usize = 100;
pub const PARTY_CHAT_MESSAGE_LIMIT: usize = 200;
pub const PARTY_CHAT_CLIENT_ID_LENGTH: usize = 20;
pub const PARTY_CHAT_CLIENT_ID_ALPHABET: &str =
    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
pub const PARTY_CHAT_TIME_GAP_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PartyChatStatus {
    #[default]
    Sent,
    Sending,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartyChatMessage {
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
    pub status: PartyChatStatus,
}

impl PartyChatMessage {
    pub fn is_sent(&self) -> bool {
        self.status == PartyChatStatus::Sent
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartyChatRoom {
    pub party_id: String,
    pub member_id: String,
    pub members: Vec<PartyMember>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartyChatMerge {
    pub messages: Vec<PartyChatMessage>,
    pub added: Vec<PartyChatMessage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartyChatRow {
    pub starts_group: bool,
    pub ends_group: bool,
    pub show_time: bool,
}

/// `mergePartyChat` (`PartyChat.kt:235-266`).
pub fn merge_party_chat(
    current: &[PartyChatMessage],
    incoming: &[PartyChatMessage],
    replace_older: bool,
    limit: usize,
) -> PartyChatMerge {
    let oldest_incoming = incoming.iter().filter_map(|message| message.id).min();
    let base: Vec<PartyChatMessage> = if replace_older && oldest_incoming.is_some() {
        let oldest = oldest_incoming.unwrap_or_default();
        current
            .iter()
            .filter(|message| message.id.is_none_or(|id| id >= oldest))
            .cloned()
            .collect()
    } else {
        current.to_vec()
    };

    let mut confirmed: BTreeMap<i64, PartyChatMessage> = BTreeMap::new();
    let mut pending: Vec<PartyChatMessage> = Vec::new();
    for message in base {
        if let Some(id) = message.id {
            confirmed.insert(id, message);
        } else {
            pending.push(message);
        }
    }

    let mut incoming_sorted = incoming.to_vec();
    incoming_sorted.sort_by_key(|message| message.id);
    let mut added: Vec<PartyChatMessage> = Vec::new();
    for message in incoming_sorted {
        let Some(id) = message.id else {
            continue;
        };
        if confirmed.contains_key(&id) {
            continue;
        }
        let local_index = message
            .client_id
            .as_deref()
            .filter(|_| message.mine)
            .and_then(|client_id| pending.iter().position(|local| local.key == client_id));
        if let Some(index) = local_index {
            let local = pending.remove(index);
            confirmed.insert(
                id,
                PartyChatMessage {
                    key: local.key,
                    ..message
                },
            );
        } else {
            confirmed.insert(id, message.clone());
            added.push(message);
        }
    }

    let mut merged: Vec<PartyChatMessage> = confirmed.into_values().collect();
    merged.extend(pending);
    let messages = if limit == 0 {
        Vec::new()
    } else if merged.len() > limit {
        merged[merged.len() - limit..].to_vec()
    } else {
        merged
    };
    PartyChatMerge { messages, added }
}

fn author(message: &PartyChatMessage) -> &str {
    if message.mine {
        ""
    } else {
        message.member_id.as_str()
    }
}

/// `partyChatRows` (`PartyChatContent.kt:108-120`).
pub fn party_chat_rows(messages: &[PartyChatMessage]) -> Vec<PartyChatRow> {
    messages
        .iter()
        .enumerate()
        .map(|(index, message)| {
            let previous = index.checked_sub(1).map(|i| &messages[i]);
            let next = messages.get(index + 1);
            let show_time =
                previous.is_none_or(|previous| message.sent_at - previous.sent_at > PARTY_CHAT_TIME_GAP_MS);
            let next_shows_time =
                next.is_some_and(|next| next.sent_at - message.sent_at > PARTY_CHAT_TIME_GAP_MS);
            let starts_group =
                show_time || previous.is_none_or(|previous| author(previous) != author(message));
            let ends_group = next.is_none_or(|next| next_shows_time || author(next) != author(message));
            PartyChatRow {
                starts_group,
                ends_group,
                show_time,
            }
        })
        .collect()
}

/// Validates a chat body as `PartyChat.send` does (`trim`, max 500 chars, non-empty).
pub fn clean_chat_body(raw: &str) -> Option<String> {
    let body = raw.trim();
    if body.is_empty() {
        return None;
    }
    Some(body.chars().take(PARTY_CHAT_MAX_LENGTH).collect())
}

/// `PartyChatPayload.toMessage` helper for tests/callers.
pub fn chat_payload_to_message(
    payload: &PartyChatPayload,
    own_member_ids: &std::collections::BTreeSet<String>,
) -> PartyChatMessage {
    payload.to_message(own_member_ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(id: i64, member_id: &str, mine: bool, sent_at: i64, client_id: Option<&str>) -> PartyChatMessage {
        PartyChatMessage {
            key: format!("id:{id}"),
            id: Some(id),
            member_id: member_id.into(),
            name: member_id.into(),
            avatar_url: None,
            avatar_color: None,
            body: format!("m{id}"),
            sent_at,
            mine,
            client_id: client_id.map(str::to_owned),
            status: PartyChatStatus::Sent,
        }
    }

    fn message(id: i64) -> PartyChatMessage {
        sent(id, "b", false, 1_000_000 + id * 1_000, None)
    }

    fn pending(client_id: &str, status: PartyChatStatus) -> PartyChatMessage {
        PartyChatMessage {
            key: client_id.into(),
            id: None,
            member_id: "a".into(),
            name: "A".into(),
            avatar_url: None,
            avatar_color: None,
            body: "hello".into(),
            sent_at: 2_000_000,
            mine: true,
            client_id: Some(client_id.into()),
            status,
        }
    }

    #[test]
    fn new_messages_are_added_in_id_order() {
        let current = vec![message(1)];
        let incoming = vec![message(3), message(2)];
        let result = merge_party_chat(&current, &incoming, false, 200);
        assert_eq!(
            result
                .messages
                .iter()
                .map(|message| message.id)
                .collect::<Vec<_>>(),
            vec![Some(1), Some(2), Some(3)]
        );
        assert_eq!(
            result.added.iter().map(|message| message.id).collect::<Vec<_>>(),
            vec![Some(2), Some(3)]
        );
    }

    #[test]
    fn duplicates_are_ignored() {
        let current = vec![message(1), message(2)];
        let incoming = vec![message(2), message(1)];
        let result = merge_party_chat(&current, &incoming, false, 200);
        assert_eq!(result.messages, current);
        assert!(result.added.is_empty());
    }

    #[test]
    fn confirmed_own_message_replaces_pending_and_keeps_its_key() {
        let body = "الحلقه 1125 من انمي one piece صدرت بالفعل";
        let mut local = pending("localAAAA0001", PartyChatStatus::Sending);
        local.body = body.into();
        let current = vec![message(1), local];
        let mut confirmed = sent(2, "a", true, 1_002_000, Some("localAAAA0001"));
        confirmed.body = body.into();
        let result = merge_party_chat(&current, &[confirmed], false, 200);
        assert_eq!(
            result.messages.iter().map(|m| m.key.as_str()).collect::<Vec<_>>(),
            vec!["id:1", "localAAAA0001"]
        );
        let last = result.messages.last().unwrap();
        assert_eq!(last.id, Some(2));
        assert_eq!(last.status, PartyChatStatus::Sent);
        assert_eq!(last.body, body);
        assert!(result.added.is_empty());
    }

    #[test]
    fn someone_else_cannot_take_over_a_pending_message() {
        let current = vec![pending("localAAAA0001", PartyChatStatus::Sending)];
        let spoof = sent(5, "b", false, 1_005_000, Some("localAAAA0001"));
        let result = merge_party_chat(&current, &[spoof], false, 200);
        assert_eq!(
            result.messages.iter().map(|m| m.key.as_str()).collect::<Vec<_>>(),
            vec!["id:5", "localAAAA0001"]
        );
        assert_eq!(result.messages.last().unwrap().status, PartyChatStatus::Sending);
        assert_eq!(
            result.added.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![Some(5)]
        );
    }

    #[test]
    fn pending_and_failed_messages_stay_at_the_bottom() {
        let current = vec![message(1), pending("localAAAA0001", PartyChatStatus::Failed)];
        let result = merge_party_chat(&current, &[message(2)], false, 200);
        let keys: Vec<&str> = result.messages.iter().map(|m| m.key.as_str()).collect();
        assert_eq!(keys, vec!["id:1", "id:2", "localAAAA0001"]);
        assert_eq!(result.messages.last().unwrap().status, PartyChatStatus::Failed);
    }

    #[test]
    fn full_catch_up_page_drops_older_messages_to_avoid_a_gap() {
        let current = vec![
            message(1),
            message(2),
            pending("localAAAA0001", PartyChatStatus::Sending),
        ];
        let page: Vec<PartyChatMessage> = (50..=149).map(message).collect();
        let result = merge_party_chat(&current, &page, true, 200);
        assert_eq!(result.messages.first().unwrap().id, Some(50));
        assert_eq!(result.messages.last().unwrap().key, "localAAAA0001");
        assert_eq!(result.messages.len(), 101);
    }

    #[test]
    fn oldest_messages_are_dropped_past_the_limit() {
        let current: Vec<PartyChatMessage> = (1..=5).map(message).collect();
        let result = merge_party_chat(&current, &[message(6)], false, 4);
        assert_eq!(
            result.messages.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![Some(3), Some(4), Some(5), Some(6)]
        );
    }

    #[test]
    fn rows_group_consecutive_messages_from_the_same_sender() {
        let messages = vec![
            sent(1, "b", false, 1_001_000, None),
            sent(2, "b", false, 1_002_000, None),
            sent(3, "c", false, 1_003_000, None),
            sent(4, "a", true, 1_004_000, None),
            sent(5, "a2", true, 1_005_000, None),
        ];
        let rows = party_chat_rows(&messages);
        assert_eq!(
            rows.iter().map(|row| row.starts_group).collect::<Vec<_>>(),
            vec![true, false, true, true, false]
        );
        assert_eq!(
            rows.iter().map(|row| row.ends_group).collect::<Vec<_>>(),
            vec![false, true, true, false, true]
        );
    }

    #[test]
    fn time_label_shows_on_first_message_and_after_long_gaps() {
        let start = 5_000_000;
        let messages = vec![
            sent(1, "b", false, start, None),
            sent(2, "b", false, start + 60_000, None),
            sent(3, "b", false, start + 60_000 + 11 * 60_000, None),
        ];
        let rows = party_chat_rows(&messages);
        assert_eq!(
            rows.iter().map(|row| row.show_time).collect::<Vec<_>>(),
            vec![true, false, true]
        );
        assert!(rows[1].ends_group);
        assert!(rows[2].starts_group);
        assert!(!rows[0].ends_group);
    }
}
