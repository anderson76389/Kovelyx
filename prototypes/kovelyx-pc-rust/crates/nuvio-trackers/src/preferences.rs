//! Continue Watching preferences and the row ordering they select
//! (`ContinueWatchingPreferencesRepository`, `ContinueWatchingSortMode`,
//! `ContinueWatchingClickAction`, `splitUpcomingItems` and `applyStreamingStyleSort`).

use crate::ContinueWatchingItem;
use crate::series::is_released_by;
use indexmap::IndexSet;
use nuvio_core::release_date::{SystemZone, parse_episode_release_epoch_ms_in};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// The per-profile store key (`ProfileScopedKey.of("continue_watching_preferences")`).
pub const STORAGE_KEY: &str = "continue_watching_preferences";

/// `ContinueWatchingSectionStyle`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum SectionStyle {
    #[default]
    Card,
    Wide,
    Poster,
}

/// `ContinueWatchingSortMode`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SortMode {
    #[default]
    Default,
    StreamingStyle,
    SplitUpcoming,
}

/// `ContinueWatchingClickAction`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ClickAction {
    #[default]
    Stream,
    Details,
    DetailsForUpcoming,
}

fn yes() -> bool {
    true
}

/// `StoredContinueWatchingPreferences`: the stored and synced payload, with its field names.
/// Every field is written (`encodeDefaults`) and unknown fields are dropped.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ContinueWatchingPreferences {
    #[serde(rename = "isVisible", default = "yes")]
    pub is_visible: bool,
    #[serde(default)]
    pub style: SectionStyle,
    #[serde(rename = "upNextFromFurthestEpisode", default = "yes")]
    pub up_next_from_furthest_episode: bool,
    #[serde(rename = "use_episode_thumbnails_in_cw", default = "yes")]
    pub use_episode_thumbnails: bool,
    #[serde(rename = "show_unaired_next_up", default = "yes")]
    pub show_unaired_next_up: bool,
    #[serde(rename = "show_premieres_in_cw", default = "yes")]
    pub show_premieres_in_cw: bool,
    #[serde(rename = "blur_continue_watching_next_up", default)]
    pub blur_next_up: bool,
    #[serde(rename = "dismissedNextUpKeys", default)]
    pub dismissed_next_up_keys: IndexSet<String>,
    #[serde(rename = "showResumePromptOnLaunch", default = "yes")]
    pub show_resume_prompt_on_launch: bool,
    #[serde(rename = "sort_mode", default)]
    pub sort_mode: SortMode,
    #[serde(rename = "click_action", default)]
    pub click_action: ClickAction,
}

impl Default for ContinueWatchingPreferences {
    fn default() -> Self {
        Self {
            is_visible: true,
            style: SectionStyle::Card,
            up_next_from_furthest_episode: true,
            use_episode_thumbnails: true,
            show_unaired_next_up: true,
            show_premieres_in_cw: true,
            blur_next_up: false,
            dismissed_next_up_keys: IndexSet::new(),
            show_resume_prompt_on_launch: true,
            sort_mode: SortMode::Default,
            click_action: ClickAction::Stream,
        }
    }
}

/// `nextUpDismissKey` / `normalizeDismissedNextUpKeys`: the content id before any `|`.
fn dismiss_key(key: &str) -> &str {
    let key = key.trim();
    key.split('|').next().unwrap_or(key)
}

impl ContinueWatchingPreferences {
    /// `loadFromDisk`: a blank or unreadable payload gives the defaults.
    pub fn from_payload(payload: Option<&str>) -> Self {
        let payload = payload.unwrap_or_default().trim();
        if payload.is_empty() {
            return Self::default();
        }
        serde_json::from_str::<Self>(payload)
            .map(|mut stored| {
                stored.normalize();
                stored
            })
            .unwrap_or_else(|_| Self::from_readable(payload))
    }

    /// The fields that can be read, when one of them holds something only a later version knows. All
    /// of them at their defaults would go back to the account with the next change.
    fn from_readable(payload: &str) -> Self {
        let Ok(serde_json::Value::Object(stored)) = serde_json::from_str(payload) else {
            return Self::default();
        };
        let mut read = Self::default();
        for (key, value) in stored {
            let mut fields = serde_json::to_value(&read).expect("preferences serialize");
            fields[key] = value;
            if let Ok(more) = serde_json::from_value(fields) {
                read = more;
            }
        }
        read.normalize();
        read
    }

    /// `persist`.
    pub fn to_payload(&self) -> String {
        serde_json::to_string(self).expect("preferences serialize")
    }

    /// `persist` over what was stored: what this version cannot read there stays, unless it was
    /// changed here.
    pub fn to_payload_over(&self, stored: Option<&str>) -> String {
        let Some(Ok(serde_json::Value::Object(mut fields))) = stored.map(serde_json::from_str) else {
            return self.to_payload();
        };
        let before = serde_json::to_value(Self::from_payload(stored)).expect("preferences serialize");
        let now = serde_json::to_value(self).expect("preferences serialize");
        for (key, value) in now.as_object().into_iter().flatten() {
            if before.get(key) != Some(value) || !fields.contains_key(key) {
                fields.insert(key.clone(), value.clone());
            }
        }
        serde_json::Value::Object(fields).to_string()
    }

    fn normalize(&mut self) {
        self.dismissed_next_up_keys = self
            .dismissed_next_up_keys
            .iter()
            .map(|key| dismiss_key(key).to_owned())
            .filter(|key| !key.is_empty())
            .collect();
    }

    /// `applyFromSync`-style replacement of the editable fields; the dismissed keys stay.
    pub fn with_settings(&self, edited: &Self) -> Self {
        Self {
            dismissed_next_up_keys: self.dismissed_next_up_keys.clone(),
            ..edited.clone()
        }
    }

    pub fn is_dismissed(&self, content_id: &str) -> bool {
        self.dismissed_next_up_keys.contains(content_id.trim())
    }

    /// `addDismissedNextUpKey`: true when the key was added.
    pub fn add_dismissed(&mut self, key: &str) -> bool {
        let key = dismiss_key(key);
        !key.is_empty() && self.dismissed_next_up_keys.insert(key.to_owned())
    }

    /// `removeDismissedNextUpKeysForContent`: true when a key was removed.
    pub fn remove_dismissed_for_content(&mut self, content_id: &str) -> bool {
        let content_id = content_id.trim();
        if content_id.is_empty() {
            return false;
        }
        let prefix = format!("{content_id}|");
        let before = self.dismissed_next_up_keys.len();
        self.dismissed_next_up_keys
            .retain(|key| key != content_id && !key.starts_with(&prefix));
        self.dismissed_next_up_keys.len() != before
    }
}

fn release_epoch_ms(item: &ContinueWatchingItem) -> Option<i64> {
    parse_episode_release_epoch_ms_in(item.released.as_deref(), &SystemZone)
}

/// `ContinueWatchingItem.isUpcoming`: a next-up episode whose release is still ahead.
pub fn is_upcoming(item: &ContinueWatchingItem, now_epoch_ms: i64) -> bool {
    item.is_next_up && release_epoch_ms(item).is_some_and(|release| release > now_epoch_ms)
}

/// The ordering step of `buildHomeContinueWatchingItems` for the deduplicated row.
pub fn sort_items(
    items: Vec<ContinueWatchingItem>,
    mode: SortMode,
    now_epoch_ms: i64,
) -> Vec<ContinueWatchingItem> {
    match mode {
        SortMode::Default | SortMode::SplitUpcoming => items,
        SortMode::StreamingStyle => streaming_style(items, now_epoch_ms),
    }
}

/// `applyStreamingStyleSort`: released items keep their recency order; unaired next-up
/// episodes follow by their raw release date, unknown dates last.
fn streaming_style(items: Vec<ContinueWatchingItem>, now_epoch_ms: i64) -> Vec<ContinueWatchingItem> {
    let (released, mut unreleased): (Vec<_>, Vec<_>) = items.into_iter().partition(|item| {
        !item.is_next_up
            || item.released.as_deref().is_none_or(|date| date.trim().is_empty())
            || is_released_by(item.released.as_deref(), true, now_epoch_ms)
    });
    unreleased.sort_by(|first, second| {
        let first = first.released.as_deref().filter(|date| !date.trim().is_empty());
        let second = second.released.as_deref().filter(|date| !date.trim().is_empty());
        match (first, second) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(first), Some(second)) => crate::kotlin_cmp(first, second),
        }
    });
    released.into_iter().chain(unreleased).collect()
}

/// `splitUpcomingItems`: with [`SortMode::SplitUpcoming`] the upcoming next-up episodes move to
/// their own row, nearest release first and unknown dates last.
pub fn split_upcoming(
    items: Vec<ContinueWatchingItem>,
    mode: SortMode,
    now_epoch_ms: i64,
) -> (Vec<ContinueWatchingItem>, Vec<ContinueWatchingItem>) {
    if mode != SortMode::SplitUpcoming {
        return (items, Vec::new());
    }
    let (mut upcoming, main): (Vec<_>, Vec<_>) = items
        .into_iter()
        .partition(|item| is_upcoming(item, now_epoch_ms));
    upcoming.sort_by(
        |first, second| match (release_epoch_ms(first), release_epoch_ms(second)) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(first), Some(second)) => first.cmp(&second),
        },
    );
    (main, upcoming)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WatchProgressEntry;

    const NOW: i64 = 1_717_200_000_000; // 2024-06-01T00:00:00Z

    fn item(id: &str, next_up: bool, released: Option<&str>) -> ContinueWatchingItem {
        let mut entry = WatchProgressEntry::new("series", id, "series", &format!("{id}:1:2"), id);
        entry.season_number = Some(1);
        entry.episode_number = Some(2);
        let mut item = entry.to_continue_watching_item();
        item.is_next_up = next_up;
        item.released = released.map(str::to_owned);
        item
    }

    fn ids(items: &[ContinueWatchingItem]) -> Vec<&str> {
        items.iter().map(|item| item.parent_meta_id.as_str()).collect()
    }

    #[test]
    fn payload_uses_the_upstream_names_and_defaults() {
        let raw = serde_json::to_value(ContinueWatchingPreferences::default()).unwrap();
        assert_eq!(
            raw,
            serde_json::json!({
                "isVisible": true,
                "style": "Card",
                "upNextFromFurthestEpisode": true,
                "use_episode_thumbnails_in_cw": true,
                "show_unaired_next_up": true,
                "show_premieres_in_cw": true,
                "blur_continue_watching_next_up": false,
                "dismissedNextUpKeys": [],
                "showResumePromptOnLaunch": true,
                "sort_mode": "DEFAULT",
                "click_action": "STREAM",
            })
        );
        let partial = ContinueWatchingPreferences::from_payload(Some(
            r#"{"style":"Wide","sort_mode":"SPLIT_UPCOMING","dismissedNextUpKeys":[" tt1|1|2 ","","tt2"],"x":1}"#,
        ));
        assert_eq!(partial.style, SectionStyle::Wide);
        assert_eq!(partial.sort_mode, SortMode::SplitUpcoming);
        assert!(partial.is_visible && partial.use_episode_thumbnails);
        assert_eq!(
            partial.dismissed_next_up_keys.iter().collect::<Vec<_>>(),
            ["tt1", "tt2"]
        );
        for broken in [None, Some(" "), Some("{"), Some(r#"{"sort_mode":"RANDOM"}"#)] {
            assert_eq!(
                ContinueWatchingPreferences::from_payload(broken),
                ContinueWatchingPreferences::default()
            );
        }
    }

    #[test]
    fn dismissed_keys_are_content_ids() {
        let mut preferences = ContinueWatchingPreferences::default();
        assert!(preferences.add_dismissed(" tt1|1|2"));
        assert!(!preferences.add_dismissed("tt1"));
        assert!(!preferences.add_dismissed("  "));
        assert!(preferences.is_dismissed(" tt1 "));
        assert!(!preferences.remove_dismissed_for_content("tt"));
        assert!(preferences.remove_dismissed_for_content("tt1"));
        assert!(!preferences.is_dismissed("tt1"));
        preferences.add_dismissed("tt3");
        let edited = ContinueWatchingPreferences {
            blur_next_up: true,
            ..ContinueWatchingPreferences::default()
        };
        let merged = preferences.with_settings(&edited);
        assert!(merged.blur_next_up && merged.is_dismissed("tt3"));
    }

    #[test]
    fn split_upcoming_moves_only_unaired_next_up_by_release() {
        let items = vec![
            item("resume", false, Some("2099-01-01")),
            item("later", true, Some("2024-06-20")),
            item("aired", true, Some("2024-05-20")),
            item("undated", true, None),
            item("sooner", true, Some("2024-06-10")),
        ];
        let (main, upcoming) = split_upcoming(items.clone(), SortMode::Default, NOW);
        assert_eq!(main, items);
        assert!(upcoming.is_empty());
        let (main, upcoming) = split_upcoming(items, SortMode::SplitUpcoming, NOW);
        assert_eq!(ids(&main), ["resume", "aired", "undated"]);
        assert_eq!(ids(&upcoming), ["sooner", "later"]);
    }

    #[test]
    fn streaming_style_puts_unreleased_last_by_raw_date() {
        let items = vec![
            item("unknown", true, Some("soon")),
            item("later", true, Some("2024-07-01")),
            item("resume", false, Some("2099-01-01")),
            item("aired", true, Some("2024-05-20")),
            item("blank", true, Some(" ")),
            item("sooner", true, Some("2024-06-10")),
        ];
        assert_eq!(
            ids(&sort_items(items.clone(), SortMode::Default, NOW)),
            ids(&items)
        );
        assert_eq!(
            ids(&sort_items(items, SortMode::StreamingStyle, NOW)),
            ["unknown", "resume", "aired", "blank", "sooner", "later"]
        );
    }
}
