//! The episodes of the followed series, day by day (`CalendarRepository`). The schedules are kept
//! by the fallback app's `calendar.rs`, which answers in JSON.
use crate::{CalendarAccount, Profile, calendar};
use futures::FutureExt;
use nuvio_sync::Accounts;
use nuvio_trackers::calendar::{
    CalendarDay, CalendarEntry, CalendarEpisode, CalendarMonth, CalendarUiState, CalendarViewMode,
};
use serde::Deserialize;
use std::{collections::BTreeMap, sync::Arc};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    key: String,
    content_id: String,
    content_type: String,
    name: String,
    poster: Option<String>,
    background: Option<String>,
    episode: CalendarEpisode,
    released_at: i64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Day {
    epoch_day: i64,
    entries: Vec<Entry>,
}
#[derive(Deserialize)]
struct Month {
    year: i32,
    month: i32,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    days: Vec<Day>,
    days_by_date: BTreeMap<String, Day>,
    today: i64,
    first_month: Month,
    last_month: Month,
    focus_day_index: usize,
    has_refreshed: bool,
    is_refreshing: bool,
    blur_unwatched_episodes: bool,
    use_episode_thumbnails: bool,
    watched_keys: Vec<String>,
    targets_signature: String,
}

impl From<Day> for CalendarDay {
    fn from(day: Day) -> Self {
        let entry = |entry: Entry| CalendarEntry {
            key: entry.key,
            content_id: entry.content_id,
            content_type: entry.content_type,
            name: entry.name,
            poster: entry.poster,
            background: entry.background,
            episode: entry.episode,
            released_at: entry.released_at,
        };
        Self {
            epoch_day: day.epoch_day,
            entries: day.entries.into_iter().map(entry).collect(),
        }
    }
}

/// What the calendar shows, and which series that is about.
pub struct Schedule {
    pub state: CalendarUiState,
    /// Changes when other series are followed, which is when the dates have to be read again.
    pub followed: String,
}

fn schedule(value: serde_json::Value) -> Option<Schedule> {
    let state: State = serde_json::from_value(value).ok()?;
    let month = |month: Month| CalendarMonth::new(month.year, month.month);
    let by_date = state.days_by_date.into_values();
    Some(Schedule {
        state: CalendarUiState {
            days: state.days.into_iter().map(CalendarDay::from).collect(),
            days_by_date: by_date.map(|day| (day.epoch_day, day.into())).collect(),
            today: state.today,
            first_month: month(state.first_month),
            last_month: month(state.last_month),
            focus_day_index: state.focus_day_index,
            has_refreshed: state.has_refreshed,
            is_refreshing: state.is_refreshing,
            blur_unwatched_episodes: state.blur_unwatched_episodes,
            use_episode_thumbnails: state.use_episode_thumbnails,
            watched_keys: state.watched_keys.into_iter().collect(),
        },
        followed: state.targets_signature,
    })
}

impl Profile {
    pub fn schedule(&self) -> Option<Schedule> {
        calendar::calendar_state_get(self.app(), self.api())
            .now_or_never()
            .and_then(schedule)
    }
    /// Reads the dates that are due in the background, of all the followed series or of these.
    /// Each step is announced as `calendar-changed`.
    pub fn refresh_schedule(&self, only: Option<Vec<String>>) {
        let _ = calendar::calendar_refresh(self.app(), self.api(), only).now_or_never();
    }
    /// Lets each reading of the dates start with those the account has and end by sending the new
    /// ones (`CalendarSync`), until the answer is dropped.
    #[must_use = "the calendar loses the account at once"]
    pub fn share_calendar(&self, accounts: Arc<Accounts>) -> CalendarAccount {
        CalendarAccount::lend(self.app(), accounts)
    }
    /// The saved series whose first episode may be near and whose dates are due.
    pub fn due_premieres(&self) -> Vec<String> {
        let premieres = calendar::calendar_premieres_get(self.app(), self.api()).now_or_never();
        let ids = premieres.and_then(|premieres| premieres.get("refreshIds").cloned());
        ids.and_then(|ids| serde_json::from_value(ids).ok())
            .unwrap_or_default()
    }

    pub fn calendar_mode(&self) -> CalendarViewMode {
        calendar::view_mode(&self.api)
    }
    pub fn set_calendar_mode(&self, mode: CalendarViewMode) -> bool {
        calendar::set_view_mode(&self.api, mode)
    }
}
