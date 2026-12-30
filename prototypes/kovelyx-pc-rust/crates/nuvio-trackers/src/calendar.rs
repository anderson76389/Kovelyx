//! Calendar (`features/calendar`): episode schedules, the calendar policy, months/days, premiere
//! candidates, followed targets, watched state and snapshots. Pure logic; shell owns sync/store.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{Duration, NaiveDate};
use nuvio_core::library::{LibraryItem, TrackingListStatus};
use nuvio_core::meta::{MetaDetails, MetaVideo};
use nuvio_core::release_date::{
    LocalZone, SystemZone, parse_episode_release_epoch_ms_in, parse_episode_release_local_date_in,
    parse_zoned_iso_date_time_to_epoch_ms,
};
use serde::{Deserialize, Serialize};

use crate::mdblist::library_models::{
    MDBLIST_DYNAMIC_LIST_KEY_PREFIX, MDBLIST_EXTERNAL_LIST_KEY_PREFIX, MDBLIST_LIKED_LIST_KEY_PREFIX,
};
use crate::progress::WatchProgressEntry;
use crate::simkl::library::status_definition_for_key;
use crate::simkl::models::SimklListStatus;
use crate::watched::{WatchedItem, watched_item_keys};

pub const HOUR_MS: i64 = 3_600_000;
pub const CALENDAR_DAY_MS: i64 = 24 * HOUR_MS;
pub const CALENDAR_MAX_EPISODES: usize = 60;
pub const CALENDAR_PAST_WINDOW_MS: i64 = 62 * CALENDAR_DAY_MS;
pub const CALENDAR_STALE_MS: i64 = 60 * CALENDAR_DAY_MS;
pub const CALENDAR_AFTER_AIR_MS: i64 = 3 * HOUR_MS;
pub const CALENDAR_MAX_WAIT_MS: i64 = 7 * CALENDAR_DAY_MS;
pub const CALENDAR_AIRING_RECHECK_MS: i64 = 2 * CALENDAR_DAY_MS;
pub const CALENDAR_RECENT_AIR_MS: i64 = 14 * CALENDAR_DAY_MS;
pub const CALENDAR_IDLE_RECHECK_MS: i64 = 14 * CALENDAR_DAY_MS;
pub const CALENDAR_ENDED_RECHECK_MS: i64 = 30 * CALENDAR_DAY_MS;
const FIRST_RETRY_MS: i64 = 30 * 60_000;
const MAX_RETRY_MS: i64 = CALENDAR_DAY_MS;
pub const CALENDAR_PAST_DAYS: i64 = 7;
pub const CALENDAR_FUTURE_DAYS: i64 = 120;
pub const CALENDAR_GRID_CELLS: usize = 42;
pub const PREMIERE_LEAD_MS: i64 = 7 * CALENDAR_DAY_MS;
pub const PREMIERE_WINDOW_MS: i64 = 7 * CALENDAR_DAY_MS;
pub const CALENDAR_MAX_PREMIERE_CANDIDATES: usize = 50;
pub const CALENDAR_MAX_TARGETS: usize = 150;
pub const CALENDAR_RECENT_PROGRESS_MS: i64 = 90 * CALENDAR_DAY_MS;
pub const CALENDAR_PULL_OVERLAP_MS: i64 = 120_000;
pub const CALENDAR_PUSH_BATCH_SIZE: usize = 100;
const AMBIGUOUS_SIBLING: &str = "__ambiguous__";

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CalendarEpisode {
    #[serde(rename = "video_id")]
    pub video_id: String,
    pub season: i32,
    pub episode: i32,
    #[serde(default)]
    pub title: Option<String>,
    pub released: String,
    #[serde(default)]
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CalendarSeries {
    #[serde(rename = "content_id")]
    pub content_id: String,
    #[serde(rename = "content_type")]
    pub content_type: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub episodes: Vec<CalendarEpisode>,
    #[serde(rename = "fetched_at")]
    pub fetched_at: i64,
    #[serde(rename = "next_refresh_at")]
    pub next_refresh_at: i64,
}

fn default_series() -> String {
    "series".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CalendarTarget {
    pub content_id: String,
    pub content_type: String,
    pub name: String,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub logo: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EpisodeSchedule {
    pub name: Option<String>,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub logo: Option<String>,
    pub episodes: Vec<CalendarEpisode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EpisodeScheduleResult {
    Found(EpisodeSchedule),
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CalendarRetry {
    pub failures: i32,
    #[serde(rename = "retry_at")]
    pub retry_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarSnapshot {
    pub series: Vec<CalendarSeries>,
    pub cursor: Option<i64>,
    pub pending: BTreeSet<String>,
    pub retries: BTreeMap<String, CalendarRetry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CalendarRemoteSeries {
    #[serde(rename = "content_id")]
    pub content_id: String,
    #[serde(rename = "content_type", default = "default_series")]
    pub content_type: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub episodes: Vec<CalendarEpisode>,
    #[serde(rename = "fetched_at")]
    pub fetched_at: i64,
    #[serde(rename = "next_refresh_at")]
    pub next_refresh_at: i64,
    #[serde(rename = "updated_at", default)]
    pub updated_at: String,
}

impl CalendarRemoteSeries {
    pub fn to_calendar_series(&self) -> CalendarSeries {
        CalendarSeries {
            content_id: self.content_id.clone(),
            content_type: self.content_type.clone(),
            name: self.name.clone(),
            poster: self.poster.clone(),
            background: self.background.clone(),
            logo: self.logo.clone(),
            episodes: self.episodes.clone(),
            fetched_at: self.fetched_at,
            next_refresh_at: self.next_refresh_at,
        }
    }
}
fn cleaned(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

pub fn normalize_series_type(kind: &str) -> String {
    let trimmed = kind.trim().to_lowercase();
    match trimmed.as_str() {
        "tv" | "show" | "series" | "tvshow" => "series".into(),
        _ => trimmed,
    }
}

pub fn is_series_library_type(kind: &str) -> bool {
    normalize_series_type(kind) == "series"
}

fn parse_release_epoch(raw: &str) -> Option<i64> {
    parse_episode_release_epoch_ms_in(Some(raw), &SystemZone)
}

fn parse_release_local_date(raw: &str) -> Option<String> {
    parse_episode_release_local_date_in(Some(raw), &SystemZone)
}

pub fn iso_date_from_epoch_day(epoch_day: i64) -> String {
    let base = NaiveDate::from_ymd_opt(1970, 1, 1).expect("epoch");
    let date = base + Duration::days(epoch_day);
    date.format("%Y-%m-%d").to_string()
}

pub fn iso_utc_timestamp(epoch_ms: i64) -> String {
    let millis = epoch_ms.rem_euclid(1000);
    let seconds = epoch_ms.div_euclid(1000);
    let day = seconds.div_euclid(86_400);
    let second_of_day = seconds.rem_euclid(86_400);
    let hour = second_of_day / 3600;
    let minute = (second_of_day % 3600) / 60;
    let second = second_of_day % 60;
    format!(
        "{}T{:02}:{:02}:{:02}.{:03}Z",
        iso_date_from_epoch_day(day),
        hour,
        minute,
        second,
        millis
    )
}

fn is_iso_day_before(released: &str, day: &str) -> bool {
    released.len() >= day.len()
        && released.as_bytes().get(4) == Some(&b'-')
        && released.as_bytes().get(7) == Some(&b'-')
        && released < day
}

pub fn trim_calendar_episodes(episodes: &[CalendarEpisode], now_ms: i64) -> Vec<CalendarEpisode> {
    let cutoff = now_ms - CALENDAR_PAST_WINDOW_MS;
    let skip_before = iso_date_from_epoch_day((cutoff - CALENDAR_DAY_MS).div_euclid(CALENDAR_DAY_MS));
    let mut seen = HashSet::new();
    let mut dated: Vec<(i64, CalendarEpisode)> = episodes
        .iter()
        .filter(|episode| !is_iso_day_before(&episode.released, &skip_before))
        .filter_map(|episode| {
            let at = parse_release_epoch(&episode.released)?;
            (at >= cutoff).then(|| (at, episode.clone()))
        })
        .collect();
    dated.sort_by_key(|(at, _)| *at);
    let dated: Vec<(i64, CalendarEpisode)> = dated
        .into_iter()
        .filter(|(_, episode)| seen.insert(((episode.season as i64) << 32) | episode.episode as i64))
        .collect();
    let split = dated
        .iter()
        .position(|(at, _)| *at > now_ms)
        .unwrap_or(dated.len());
    let upcoming = (dated.len() - split)
        .min((CALENDAR_MAX_EPISODES / 2).max(CALENDAR_MAX_EPISODES.saturating_sub(split)));
    let aired = split.min(CALENDAR_MAX_EPISODES.saturating_sub(upcoming));
    dated[split - aired..split + upcoming]
        .iter()
        .map(|(_, episode)| episode.clone())
        .collect()
}

pub fn next_calendar_refresh_at(episodes: &[CalendarEpisode], now_ms: i64, has_older_episodes: bool) -> i64 {
    let mut upcoming = i64::MAX;
    let mut latest_aired = i64::MIN;
    for episode in episodes {
        let Some(at) = parse_release_epoch(&episode.released) else {
            continue;
        };
        if at > now_ms {
            upcoming = upcoming.min(at);
        } else {
            latest_aired = latest_aired.max(at);
        }
    }
    if upcoming != i64::MAX {
        (upcoming + CALENDAR_AFTER_AIR_MS).min(now_ms + CALENDAR_MAX_WAIT_MS)
    } else if latest_aired >= now_ms - CALENDAR_RECENT_AIR_MS {
        now_ms + CALENDAR_AIRING_RECHECK_MS
    } else if latest_aired != i64::MIN {
        now_ms + CALENDAR_MAX_WAIT_MS
    } else if has_older_episodes {
        now_ms + CALENDAR_ENDED_RECHECK_MS
    } else {
        now_ms + CALENDAR_IDLE_RECHECK_MS
    }
}

pub fn calendar_retry_at(failures: i32, now_ms: i64) -> i64 {
    let shift = (failures - 1).clamp(0, 6) as u32;
    now_ms + (FIRST_RETRY_MS << shift).min(MAX_RETRY_MS)
}

pub fn is_calendar_due(series: Option<&CalendarSeries>, retry_at: Option<i64>, now_ms: i64) -> bool {
    if retry_at.is_some_and(|retry| retry > now_ms) {
        return false;
    }
    series.is_none_or(|series| series.next_refresh_at <= now_ms)
}

pub fn is_calendar_stale(series: &CalendarSeries, now_ms: i64) -> bool {
    series.fetched_at < now_ms - CALENDAR_STALE_MS
}

pub fn meta_to_episode_schedule(meta: &MetaDetails) -> EpisodeSchedule {
    EpisodeSchedule {
        name: cleaned(Some(meta.name.as_str())),
        poster: cleaned(meta.poster.as_deref()),
        background: cleaned(meta.background.as_deref()),
        logo: cleaned(meta.logo.as_deref()),
        episodes: meta.videos.iter().filter_map(video_to_calendar_episode).collect(),
    }
}

fn video_to_calendar_episode(video: &MetaVideo) -> Option<CalendarEpisode> {
    let video_id = cleaned(Some(video.id.as_str()))?;
    let season = video.season.filter(|season| *season > 0)?;
    let episode = video.episode.filter(|episode| *episode > 0)?;
    let released = cleaned(video.released.as_deref())?;
    Some(CalendarEpisode {
        video_id,
        season,
        episode,
        title: cleaned(Some(video.title.as_str())),
        released,
        thumbnail: cleaned(video.thumbnail.as_deref()),
    })
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CalendarViewMode {
    #[default]
    Month,
    Agenda,
}

impl CalendarViewMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Month => "MONTH",
            Self::Agenda => "AGENDA",
        }
    }
    pub fn parse(value: &str) -> Self {
        if value == "AGENDA" {
            Self::Agenda
        } else {
            Self::Month
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CalendarEntry {
    pub key: String,
    pub content_id: String,
    pub content_type: String,
    pub name: String,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub episode: CalendarEpisode,
    pub released_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CalendarDay {
    pub epoch_day: i64,
    pub entries: Vec<CalendarEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct CalendarMonth {
    pub year: i32,
    pub month: i32,
}

impl CalendarMonth {
    pub fn new(year: i32, month: i32) -> Self {
        Self { year, month }
    }
    pub fn index(self) -> i32 {
        self.year * 12 + self.month - 1
    }
    pub fn first_day(self) -> i64 {
        let date = format!("{:04}-{:02}-01", self.year, self.month);
        nuvio_core::release_date::iso_epoch_day(&date).unwrap_or(0)
    }
    pub fn length(self) -> i32 {
        (self.plus(1).first_day() - self.first_day()) as i32
    }
    pub fn plus(self, months: i32) -> Self {
        Self::from_index(self.index() + months)
    }
    pub fn from_index(index: i32) -> Self {
        Self {
            year: index.div_euclid(12),
            month: index.rem_euclid(12) + 1,
        }
    }
    pub fn of(epoch_day: i64) -> Self {
        let date = iso_date_from_epoch_day(epoch_day);
        Self {
            year: date[0..4].parse().unwrap_or(1970),
            month: date[5..7].parse().unwrap_or(1),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CalendarMonthCell {
    pub epoch_day: i64,
    pub day_of_month: i32,
    pub in_month: bool,
    pub is_today: bool,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub overflow: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CalendarArtwork {
    pub blur_unwatched_episodes: bool,
    pub use_episode_thumbnails: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CalendarUiState {
    pub days: Vec<CalendarDay>,
    pub days_by_date: BTreeMap<i64, CalendarDay>,
    pub today: i64,
    pub first_month: CalendarMonth,
    pub last_month: CalendarMonth,
    pub focus_day_index: usize,
    pub has_refreshed: bool,
    pub is_refreshing: bool,
    pub blur_unwatched_episodes: bool,
    pub use_episode_thumbnails: bool,
    pub watched_keys: HashSet<String>,
}

impl CalendarUiState {
    pub fn is_loading(&self) -> bool {
        self.days_by_date.is_empty() && (self.is_refreshing || !self.has_refreshed)
    }
}

pub fn calendar_today(now_ms: i64) -> i64 {
    SystemZone
        .local_iso_date_at(now_ms)
        .and_then(|date| nuvio_core::release_date::iso_epoch_day(&date))
        .unwrap_or_else(|| now_ms.div_euclid(CALENDAR_DAY_MS))
}

pub fn iso_day_of_week(epoch_day: i64) -> i32 {
    (epoch_day + 3).rem_euclid(7) as i32 + 1
}

pub fn build_calendar_days(series: &[CalendarSeries], from: i64, to: i64) -> Vec<CalendarDay> {
    let mut buckets: BTreeMap<i64, Vec<CalendarEntry>> = BTreeMap::new();
    let mut seen = HashSet::new();
    for show in series {
        for episode in &show.episodes {
            let Some(date) = parse_release_local_date(&episode.released) else {
                continue;
            };
            let Some(epoch_day) = nuvio_core::release_date::iso_epoch_day(&date) else {
                continue;
            };
            if epoch_day < from || epoch_day > to {
                continue;
            }
            let Some(released_at) = parse_release_epoch(&episode.released) else {
                continue;
            };
            if !seen.insert(format!(
                "{}|{}|{}|{}",
                show.name.to_lowercase(),
                episode.season,
                episode.episode,
                episode.released
            )) {
                continue;
            }
            buckets.entry(epoch_day).or_default().push(CalendarEntry {
                key: format!("{}|{}", show.content_id, episode.video_id),
                content_id: show.content_id.clone(),
                content_type: show.content_type.clone(),
                name: if show.name.trim().is_empty() {
                    show.content_id.clone()
                } else {
                    show.name.clone()
                },
                poster: show.poster.clone(),
                background: show.background.clone(),
                episode: episode.clone(),
                released_at,
            });
        }
    }
    buckets
        .into_iter()
        .map(|(epoch_day, mut entries)| {
            entries.sort_by(|a, b| {
                a.released_at
                    .cmp(&b.released_at)
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                    .then_with(|| a.episode.season.cmp(&b.episode.season))
                    .then_with(|| a.episode.episode.cmp(&b.episode.episode))
            });
            CalendarDay { epoch_day, entries }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub fn build_calendar_ui_state(
    series: &[CalendarSeries],
    today: i64,
    is_refreshing: bool,
    has_refreshed: bool,
    artwork: &CalendarArtwork,
    is_watched: impl Fn(&CalendarEntry) -> bool,
) -> CalendarUiState {
    let first_month = CalendarMonth::of(today).plus(-1);
    let all_days = build_calendar_days(series, first_month.first_day(), today + CALENDAR_FUTURE_DAYS);
    let watched_keys = if artwork.blur_unwatched_episodes {
        all_days
            .iter()
            .flat_map(|day| day.entries.iter())
            .filter(|entry| is_watched(entry))
            .map(|entry| entry.key.clone())
            .collect()
    } else {
        HashSet::new()
    };
    let days: Vec<CalendarDay> = all_days
        .iter()
        .filter(|day| day.epoch_day >= today - CALENDAR_PAST_DAYS)
        .cloned()
        .collect();
    let last_data_month = all_days.last().map(|day| CalendarMonth::of(day.epoch_day));
    let focus_day_index = days
        .iter()
        .position(|day| day.epoch_day >= today)
        .unwrap_or_else(|| days.len().saturating_sub(1));
    CalendarUiState {
        days,
        days_by_date: all_days.into_iter().map(|day| (day.epoch_day, day)).collect(),
        today,
        first_month,
        last_month: [Some(CalendarMonth::of(today).plus(1)), last_data_month]
            .into_iter()
            .flatten()
            .max()
            .unwrap_or_default(),
        focus_day_index,
        has_refreshed,
        is_refreshing,
        blur_unwatched_episodes: artwork.blur_unwatched_episodes,
        use_episode_thumbnails: artwork.use_episode_thumbnails,
        watched_keys,
    }
}

pub fn build_month_grid(
    month: CalendarMonth,
    first_day_of_week: i32,
    today: i64,
    days_by_date: &BTreeMap<i64, CalendarDay>,
) -> Vec<CalendarMonthCell> {
    let first = month.first_day();
    let end = first + i64::from(month.length());
    let start = first - i64::from((iso_day_of_week(first) - first_day_of_week + 7) % 7);
    (0..CALENDAR_GRID_CELLS as i64)
        .map(|index| {
            let epoch_day = start + index;
            let mut shows: Vec<&CalendarEntry> = Vec::new();
            let mut ids = HashSet::new();
            if let Some(day) = days_by_date.get(&epoch_day) {
                for entry in &day.entries {
                    if ids.insert(entry.content_id.clone()) {
                        shows.push(entry);
                    }
                }
            }
            let lead = shows.first();
            CalendarMonthCell {
                epoch_day,
                day_of_month: iso_date_from_epoch_day(epoch_day)[8..10].parse().unwrap_or(0),
                in_month: epoch_day >= first && epoch_day < end,
                is_today: epoch_day == today,
                poster: lead.and_then(|entry| entry.poster.clone()),
                background: lead.and_then(|entry| entry.background.clone()),
                overflow: shows.len().saturating_sub(1),
            }
        })
        .collect()
}

pub fn next_calendar_day_with_episodes(days_by_date: &BTreeMap<i64, CalendarDay>, after: i64) -> Option<i64> {
    days_by_date.keys().copied().filter(|day| *day > after).min()
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CalendarWatched {
    pub watched_keys: HashSet<String>,
    pub completed_episodes: HashSet<String>,
}

impl CalendarWatched {
    pub fn contains(&self, entry: &CalendarEntry) -> bool {
        self.contains_with_anime(entry, |_, _| false)
    }
    pub fn contains_with_anime(
        &self,
        entry: &CalendarEntry,
        anime_watched: impl Fn(&str, i32) -> bool,
    ) -> bool {
        let episode = &entry.episode;
        watched_item_keys(
            &entry.content_type,
            &entry.content_id,
            Some(episode.season),
            Some(episode.episode),
        )
        .iter()
        .any(|key| self.watched_keys.contains(key))
            || self.completed_episodes.contains(&episode_key(
                &entry.content_id,
                episode.season,
                episode.episode,
            ))
            || anime_watched(&episode.video_id, episode.episode)
    }
}

fn episode_key(content_id: &str, season: i32, episode: i32) -> String {
    format!("{content_id}|{season}|{episode}")
}

pub fn completed_calendar_episodes(entries: &[WatchProgressEntry]) -> HashSet<String> {
    entries
        .iter()
        .filter(|entry| entry.is_effectively_completed())
        .filter_map(|entry| {
            let season = entry.season_number?;
            let episode = entry.episode_number?;
            Some(episode_key(&entry.parent_meta_id, season, episode))
        })
        .collect()
}

pub fn valid_sibling_ids(siblings: &HashMap<String, HashSet<String>>, id: &str) -> HashSet<String> {
    let Some(known) = siblings.get(id) else {
        return HashSet::from([id.to_string()]);
    };
    if known.contains(AMBIGUOUS_SIBLING) {
        return HashSet::from([id.to_string()]);
    }
    let mut result: HashSet<String> = known
        .iter()
        .filter(|sibling| {
            !siblings
                .get(*sibling)
                .is_some_and(|known| known.contains(AMBIGUOUS_SIBLING))
        })
        .cloned()
        .collect();
    result.insert(id.to_string());
    result
}

pub fn video_series_id(video_id: &str) -> Option<String> {
    let first = video_id.find(':')?;
    if first == 0 {
        return None;
    }
    if video_id.starts_with("tt") && first > 2 && video_id[2..first].chars().all(|c| c.is_ascii_digit()) {
        return Some(video_id[..first].to_string());
    }
    let second = video_id[first + 1..].find(':').map(|offset| first + 1 + offset)?;
    if second <= first + 1 {
        return None;
    }
    let namespace = &video_id[..first];
    const NAMESPACES: [&str; 8] = [
        "kitsu", "mal", "anilist", "anidb", "tmdb", "tvdb", "trakt", "simkl",
    ];
    if !NAMESPACES
        .iter()
        .any(|known| known.eq_ignore_ascii_case(namespace))
    {
        return None;
    }
    Some(video_id[..second].to_string())
}
fn is_trackable(id: &str) -> bool {
    !id.trim().is_empty() && !nuvio_core::library::is_server_item_id(Some(id))
}

fn is_followed_list(item: &LibraryItem) -> bool {
    item.list_keys.is_empty()
        || item.list_keys.iter().any(|key| {
            !key.starts_with(MDBLIST_DYNAMIC_LIST_KEY_PREFIX)
                && !key.starts_with(MDBLIST_EXTERNAL_LIST_KEY_PREFIX)
                && !key.starts_with(MDBLIST_LIKED_LIST_KEY_PREFIX)
        })
}

fn simkl_status(item: &LibraryItem) -> Option<SimklListStatus> {
    item.list_keys
        .iter()
        .find_map(|key| status_definition_for_key(key).map(|definition| definition.status))
}

/// `isPausedOrDropped`: a Simkl list, or the Nuvio library status (upstream PR #3061).
fn is_paused_or_dropped(item: &LibraryItem) -> bool {
    matches!(
        simkl_status(item),
        Some(SimklListStatus::Dropped | SimklListStatus::OnHold)
    ) || matches!(
        item.status,
        Some(TrackingListStatus::Dropped | TrackingListStatus::OnHold)
    )
}

fn follow_rank(item: &LibraryItem) -> i32 {
    match simkl_status(item) {
        Some(SimklListStatus::Watching) => 0,
        None => 1,
        Some(SimklListStatus::PlanToWatch) => 2,
        _ => 3,
    }
}

fn library_to_target(item: &LibraryItem) -> CalendarTarget {
    CalendarTarget {
        content_id: item.id.clone(),
        content_type: item.kind.clone(),
        name: item.name.clone(),
        poster: item.poster.clone(),
        background: item.banner.clone(),
        logo: item.logo.clone(),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn calendar_targets(
    library: &[LibraryItem],
    progress: &[WatchProgressEntry],
    now_ms: i64,
    is_dropped: impl Fn(&str) -> bool,
    watched: &[WatchedItem],
    siblings: &HashMap<String, HashSet<String>>,
    upcoming_ids: &HashSet<String>,
    limit: usize,
) -> Vec<CalendarTarget> {
    let mut targets: Vec<CalendarTarget> = Vec::new();
    let mut followed_ids: HashSet<String> = HashSet::new();
    let recent_cutoff = now_ms - CALENDAR_RECENT_PROGRESS_MS;
    let dropped_in_library: HashSet<String> = library
        .iter()
        .filter(|item| is_paused_or_dropped(item))
        .map(|item| item.id.clone())
        .collect();
    let is_left_out = |id: &str| is_dropped(id) || dropped_in_library.contains(id);
    let mut history: Vec<(i64, CalendarTarget)> = Vec::new();
    for entry in progress {
        if !is_series_library_type(&entry.parent_meta_type) || !is_trackable(&entry.parent_meta_id) {
            continue;
        }
        if is_left_out(&entry.parent_meta_id) {
            continue;
        }
        history.push((
            entry.last_updated_epoch_ms,
            CalendarTarget {
                content_id: entry.parent_meta_id.clone(),
                content_type: entry.parent_meta_type.clone(),
                name: entry.title.clone(),
                poster: entry.poster.clone(),
                background: entry.background.clone(),
                logo: entry.logo.clone(),
            },
        ));
    }
    for item in watched {
        if !is_series_library_type(&item.kind) || !is_trackable(&item.id) || is_left_out(&item.id) {
            continue;
        }
        history.push((
            item.marked_at_epoch_ms,
            CalendarTarget {
                content_id: item.id.clone(),
                content_type: item.kind.clone(),
                name: item.name.clone(),
                poster: item.poster.clone(),
                background: None,
                logo: None,
            },
        ));
    }
    history.sort_by_key(|(watched_at, _)| std::cmp::Reverse(*watched_at));
    let mut library_series: Vec<&LibraryItem> = library
        .iter()
        .filter(|item| {
            is_series_library_type(&item.kind)
                && is_trackable(&item.id)
                && is_followed_list(item)
                && !is_dropped(&item.id)
                && !is_paused_or_dropped(item)
        })
        .collect();
    library_series.sort_by(|a, b| {
        follow_rank(a)
            .cmp(&follow_rank(b))
            .then_with(|| b.saved_at_epoch_ms.cmp(&a.saved_at_epoch_ms))
    });
    let (completed, active): (Vec<&LibraryItem>, Vec<&LibraryItem>) = library_series
        .into_iter()
        .partition(|item| simkl_status(item) == Some(SimklListStatus::Completed));
    for (watched_at, target) in &history {
        if *watched_at >= recent_cutoff {
            let ids = valid_sibling_ids(siblings, &target.content_id);
            if !ids.iter().any(|id| followed_ids.contains(id)) {
                followed_ids.extend(ids);
                targets.push(target.clone());
            }
        }
    }
    for item in active {
        let target = library_to_target(item);
        let ids = valid_sibling_ids(siblings, &target.content_id);
        if !ids.iter().any(|id| followed_ids.contains(id)) {
            followed_ids.extend(ids);
            targets.push(target);
        }
    }
    for (_, target) in &history {
        let ids = valid_sibling_ids(siblings, &target.content_id);
        if !ids.iter().any(|id| followed_ids.contains(id)) {
            followed_ids.extend(ids);
            targets.push(target.clone());
        }
    }
    for item in completed {
        let target = library_to_target(item);
        let ids = valid_sibling_ids(siblings, &target.content_id);
        if !ids.iter().any(|id| followed_ids.contains(id)) {
            followed_ids.extend(ids);
            targets.push(target);
        }
    }
    let upcoming_past_limit: Vec<CalendarTarget> = targets
        .iter()
        .skip(limit)
        .filter(|target| {
            valid_sibling_ids(siblings, &target.content_id)
                .iter()
                .any(|id| upcoming_ids.contains(id))
        })
        .cloned()
        .collect();
    let mut result: Vec<CalendarTarget> = targets.into_iter().take(limit).collect();
    result.extend(upcoming_past_limit);
    result
}

fn release_start_year(release_info: Option<&str>) -> Option<i32> {
    let text = release_info?;
    let bytes = text.as_bytes();
    if bytes.len() < 4 {
        return None;
    }
    for index in 0..=bytes.len() - 4 {
        if bytes[index..index + 4].iter().all(|b| b.is_ascii_digit()) {
            return text[index..index + 4].parse().ok();
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub fn calendar_premiere_candidates(
    library: &[LibraryItem],
    progress_content_ids: &HashSet<String>,
    progress_series_ids: &HashSet<String>,
    watched_content_ids: &HashSet<String>,
    siblings: &HashMap<String, HashSet<String>>,
    is_dropped: impl Fn(&str) -> bool,
    current_year: i32,
    limit: usize,
) -> Vec<CalendarTarget> {
    let mut items: Vec<&LibraryItem> = library
        .iter()
        .filter(|item| is_series_library_type(&item.kind) && is_trackable(&item.id) && is_followed_list(item))
        .filter(|item| {
            release_start_year(item.release_info.as_deref())
                .map(|year| year >= current_year - 1)
                .unwrap_or(true)
        })
        .filter(|item| {
            let ids = valid_sibling_ids(siblings, &item.id);
            !(progress_series_ids.contains(&item.id)
                || ids
                    .iter()
                    .any(|id| progress_content_ids.contains(id) || watched_content_ids.contains(id)))
        })
        .filter(|item| !is_dropped(&item.id) && !is_paused_or_dropped(item))
        .collect();
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert(item.id.clone()));
    items.sort_by_key(|item| std::cmp::Reverse(item.saved_at_epoch_ms));
    items.into_iter().take(limit).map(library_to_target).collect()
}

pub fn premiere_episode(series: &CalendarSeries) -> Option<&CalendarEpisode> {
    series
        .episodes
        .iter()
        .find(|episode| episode.season == 1 && episode.episode == 1)
}

pub fn needs_premiere_check(series: Option<&CalendarSeries>, now_ms: i64) -> bool {
    let Some(series) = series else {
        return true;
    };
    if series.episodes.is_empty() {
        return true;
    }
    let Some(premiere) = premiere_episode(series) else {
        return false;
    };
    match parse_release_epoch(&premiere.released) {
        Some(released_at) => released_at > now_ms - PREMIERE_WINDOW_MS,
        None => true,
    }
}

pub fn calendar_snapshot_with_results(
    snapshot: &CalendarSnapshot,
    results: &[(CalendarTarget, EpisodeScheduleResult)],
    now_ms: i64,
) -> CalendarSnapshot {
    if results.is_empty() {
        return snapshot.clone();
    }
    let mut by_id: Vec<(String, CalendarSeries)> = snapshot
        .series
        .iter()
        .map(|series| (series.content_id.clone(), series.clone()))
        .collect();
    let mut pending = snapshot.pending.clone();
    let mut retries = snapshot.retries.clone();
    for (target, result) in results {
        let id = &target.content_id;
        match result {
            EpisodeScheduleResult::Found(schedule) => {
                let episodes = trim_calendar_episodes(&schedule.episodes, now_ms);
                let has_older = episodes.is_empty()
                    && schedule
                        .episodes
                        .iter()
                        .any(|episode| parse_release_epoch(&episode.released).is_some());
                let series = CalendarSeries {
                    content_id: id.clone(),
                    content_type: target.content_type.clone(),
                    name: schedule.name.clone().unwrap_or_else(|| target.name.clone()),
                    poster: schedule.poster.clone().or_else(|| target.poster.clone()),
                    background: schedule.background.clone().or_else(|| target.background.clone()),
                    logo: schedule.logo.clone().or_else(|| target.logo.clone()),
                    episodes: episodes.clone(),
                    fetched_at: now_ms,
                    next_refresh_at: next_calendar_refresh_at(&episodes, now_ms, has_older),
                };
                if let Some(existing) = by_id.iter_mut().find(|(key, _)| key == id) {
                    existing.1 = series;
                } else {
                    by_id.push((id.clone(), series));
                }
                pending.insert(id.clone());
                retries.remove(id);
            }
            EpisodeScheduleResult::Failed => {
                let failures = retries.get(id).map_or(0, |retry| retry.failures) + 1;
                retries.insert(
                    id.clone(),
                    CalendarRetry {
                        failures,
                        retry_at: calendar_retry_at(failures, now_ms),
                    },
                );
            }
        }
    }
    CalendarSnapshot {
        series: by_id.into_iter().map(|(_, series)| series).collect(),
        cursor: snapshot.cursor,
        pending,
        retries,
    }
}

pub fn calendar_snapshot_with_remote(
    snapshot: &CalendarSnapshot,
    rows: &[CalendarRemoteSeries],
) -> CalendarSnapshot {
    if rows.is_empty() {
        return snapshot.clone();
    }
    let mut by_id: Vec<(String, CalendarSeries)> = snapshot
        .series
        .iter()
        .map(|series| (series.content_id.clone(), series.clone()))
        .collect();
    let mut superseded = HashSet::new();
    for row in rows {
        let newer = by_id
            .iter()
            .find(|(id, _)| id == &row.content_id)
            .is_none_or(|(_, local)| row.fetched_at > local.fetched_at);
        if newer {
            let series = row.to_calendar_series();
            if let Some(existing) = by_id.iter_mut().find(|(id, _)| id == &row.content_id) {
                existing.1 = series;
            } else {
                by_id.push((row.content_id.clone(), series));
            }
            superseded.insert(row.content_id.clone());
        }
    }
    let newest_cursor = rows
        .iter()
        .filter_map(|row| parse_zoned_iso_date_time_to_epoch_ms(&row.updated_at))
        .chain(snapshot.cursor)
        .max();
    CalendarSnapshot {
        series: by_id.into_iter().map(|(_, series)| series).collect(),
        cursor: newest_cursor,
        pending: snapshot
            .pending
            .iter()
            .filter(|id| !superseded.contains(*id))
            .cloned()
            .collect(),
        retries: snapshot.retries.clone(),
    }
}

pub fn calendar_snapshot_pruned(
    snapshot: &CalendarSnapshot,
    tracked_ids: &HashSet<String>,
    now_ms: i64,
) -> CalendarSnapshot {
    let kept: Vec<CalendarSeries> = snapshot
        .series
        .iter()
        .filter(|series| tracked_ids.contains(&series.content_id) || !is_calendar_stale(series, now_ms))
        .cloned()
        .collect();
    if kept.len() == snapshot.series.len() && snapshot.retries.keys().all(|id| tracked_ids.contains(id)) {
        return snapshot.clone();
    }
    let kept_ids: HashSet<String> = kept.iter().map(|series| series.content_id.clone()).collect();
    CalendarSnapshot {
        series: kept,
        cursor: snapshot.cursor,
        pending: snapshot
            .pending
            .iter()
            .filter(|id| kept_ids.contains(*id))
            .cloned()
            .collect(),
        retries: snapshot
            .retries
            .iter()
            .filter(|(id, _)| tracked_ids.contains(*id))
            .map(|(id, retry)| (id.clone(), retry.clone()))
            .collect(),
    }
}

pub fn calendar_pull_since(cursor: Option<i64>) -> Option<String> {
    cursor.map(|cursor| iso_utc_timestamp(cursor - CALENDAR_PULL_OVERLAP_MS))
}

pub fn encode_calendar_push(series: &[CalendarSeries]) -> serde_json::Value {
    fn strip_nulls(value: serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(map) => serde_json::Value::Object(
                map.into_iter()
                    .filter(|(_, value)| !value.is_null())
                    .map(|(key, value)| (key, strip_nulls(value)))
                    .collect(),
            ),
            serde_json::Value::Array(items) => {
                serde_json::Value::Array(items.into_iter().map(strip_nulls).collect())
            }
            other => other,
        }
    }
    strip_nulls(serde_json::to_value(series).unwrap_or(serde_json::Value::Null))
}

pub fn current_year() -> i32 {
    nuvio_core::release_date::today_iso_date()
        .get(0..4)
        .and_then(|year| year.parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn now_ms() -> i64 {
        parse_zoned_iso_date_time_to_epoch_ms("2026-11-30T12:00:00Z").unwrap()
    }

    fn episode(number: i32, released: &str) -> CalendarEpisode {
        CalendarEpisode {
            video_id: format!("v{number}"),
            season: 1,
            episode: number,
            title: None,
            released: released.into(),
            thumbnail: None,
        }
    }

    fn series(id: &str, fetched: i64, next: i64) -> CalendarSeries {
        CalendarSeries {
            content_id: id.into(),
            content_type: "series".into(),
            name: id.into(),
            fetched_at: fetched,
            next_refresh_at: next,
            ..Default::default()
        }
    }

    // CalendarDaysTest.monthsStepAcrossYearsAndKnowTheirLength
    #[test]
    fn months_step_across_years_and_know_their_length() {
        let january = CalendarMonth::new(2026, 1);
        assert_eq!(january.plus(-1), CalendarMonth::new(2025, 12));
        assert_eq!(january.plus(13), CalendarMonth::new(2027, 2));
        assert_eq!(CalendarMonth::new(2024, 2).length(), 29);
        assert_eq!(
            CalendarMonth::of(nuvio_core::release_date::iso_epoch_day("2026-11-30").unwrap()).first_day(),
            nuvio_core::release_date::iso_epoch_day("2026-11-01").unwrap()
        );
        assert_eq!(CalendarMonth::from_index(january.index()), january);
    }

    // CalendarDaysTest.weekdaysFollowIsoNumbering + gridStartsOnTheChosenFirstDayOfWeek
    #[test]
    fn weekdays_and_grids_follow_iso_numbering() {
        let today = nuvio_core::release_date::iso_epoch_day("2026-11-30").unwrap();
        assert_eq!(iso_day_of_week(0), 4);
        assert_eq!(iso_day_of_week(today), 1);
        assert_eq!(
            iso_day_of_week(nuvio_core::release_date::iso_epoch_day("2026-11-29").unwrap()),
            7
        );
        let november = CalendarMonth::new(2026, 11);
        let sunday = build_month_grid(november, 7, today, &BTreeMap::new());
        let monday = build_month_grid(november, 1, today, &BTreeMap::new());
        assert_eq!(
            sunday[0].epoch_day,
            nuvio_core::release_date::iso_epoch_day("2026-11-01").unwrap()
        );
        assert_eq!(
            monday[0].epoch_day,
            nuvio_core::release_date::iso_epoch_day("2026-10-26").unwrap()
        );
        assert_eq!(monday.len(), CALENDAR_GRID_CELLS);
        assert!(!monday[0].in_month);
        assert!(monday.iter().find(|c| c.is_today).unwrap().in_month);
    }

    // CalendarDaysTest.gridCellsShowTheFirstShowAndCountTheRest + theSameEpisodeFromSiblingEntriesIsShownOnce
    #[test]
    fn days_sort_dedupe_and_grid_cells_show_lead_and_overflow() {
        let today = nuvio_core::release_date::iso_epoch_day("2026-11-30").unwrap();
        let mut s1 = series("tt1", 0, 0);
        s1.poster = Some("one".into());
        s1.episodes = vec![episode(1, "2026-11-30T12:00:00Z")];
        let mut s2 = series("tt2", 0, 0);
        s2.poster = Some("two".into());
        s2.episodes = vec![
            episode(1, "2026-11-30T10:00:00Z"),
            episode(2, "2026-11-30T11:00:00Z"),
        ];
        let day = build_calendar_days(&[s1, s2], today, today).remove(0);
        assert_eq!(
            day.entries
                .iter()
                .map(|e| e.content_id.as_str())
                .collect::<Vec<_>>(),
            vec!["tt2", "tt2", "tt1"]
        );
        let cell = build_month_grid(
            CalendarMonth::new(2026, 11),
            1,
            today,
            &BTreeMap::from([(today, day)]),
        )
        .into_iter()
        .find(|c| c.is_today)
        .unwrap();
        assert_eq!(cell.poster.as_deref(), Some("two"));
        assert_eq!(cell.overflow, 1);
    }

    // CalendarDaysTest.stateCoversLastMonthAndFocusesTheNextAiringDay
    #[test]
    fn state_covers_past_month_and_focuses_next_airing_day() {
        let today = nuvio_core::release_date::iso_epoch_day("2026-11-30").unwrap();
        let mut s = series("tt1", 0, 0);
        s.episodes = vec![
            episode(1, "2026-10-01"),
            episode(2, "2026-11-20"),
            episode(3, "2026-12-03"),
            episode(4, "2027-06-01"),
        ];
        let state = build_calendar_ui_state(&[s], today, false, true, &CalendarArtwork::default(), |_| false);
        assert_eq!(state.first_month, CalendarMonth::new(2026, 10));
        assert_eq!(state.last_month, CalendarMonth::new(2026, 12));
        assert_eq!(state.days_by_date.len(), 3);
        assert_eq!(
            state.days.iter().map(|d| d.epoch_day).collect::<Vec<_>>(),
            vec![nuvio_core::release_date::iso_epoch_day("2026-12-03").unwrap()]
        );
        assert_eq!(state.focus_day_index, 0);
        assert!(!state.is_loading());
        assert_eq!(
            next_calendar_day_with_episodes(&state.days_by_date, today),
            nuvio_core::release_date::iso_epoch_day("2026-12-03")
        );
        assert_eq!(
            next_calendar_day_with_episodes(
                &state.days_by_date,
                nuvio_core::release_date::iso_epoch_day("2026-12-03").unwrap()
            ),
            None
        );
    }

    // CalendarDaysTest.watchedEpisodesAreTrackedOnlyWhileBlurIsOn + completedProgressAndWatchedMarksCountAsWatched
    #[test]
    fn watched_keys_tracked_only_while_blur_on_and_completed_progress_counts() {
        let today = nuvio_core::release_date::iso_epoch_day("2026-11-30").unwrap();
        let mut s = series("tt1", 0, 0);
        s.episodes = vec![episode(1, "2026-11-25"), episode(2, "2026-11-26")];
        let blur = build_calendar_ui_state(
            &[s.clone()],
            today,
            false,
            true,
            &CalendarArtwork {
                blur_unwatched_episodes: true,
                use_episode_thumbnails: false,
            },
            |e| e.episode.episode == 1,
        );
        let plain = build_calendar_ui_state(&[s], today, false, true, &CalendarArtwork::default(), |e| {
            e.episode.episode == 1
        });
        assert_eq!(blur.watched_keys, HashSet::from(["tt1|v1".to_string()]));
        assert!(!blur.use_episode_thumbnails);
        assert!(plain.watched_keys.is_empty());
        let mut entry_progress = WatchProgressEntry::new("series", "tt1", "series", "tt1:1:2", "tt1");
        entry_progress.season_number = Some(1);
        entry_progress.episode_number = Some(2);
        entry_progress.is_completed = true;
        let completed = completed_calendar_episodes(&[entry_progress]);
        let watched = CalendarWatched {
            watched_keys: watched_item_keys("series", "tt1", Some(1), Some(1))
                .into_iter()
                .collect(),
            completed_episodes: completed.clone(),
        };
        assert_eq!(completed, HashSet::from(["tt1|1|2".to_string()]));
        let entry = CalendarEntry {
            key: "tt1|v1".into(),
            content_id: "tt1".into(),
            content_type: "series".into(),
            name: "tt1".into(),
            poster: None,
            background: None,
            episode: episode(1, "2026-11-25"),
            released_at: 0,
        };
        assert!(watched.contains(&entry));
    }

    // CalendarPolicyTest: trimKeepsTheRecentWindowSortedAndDropsOlderEpisodes, trimRemovesDuplicateSeasonAndEpisodeNumbers, trimCapsTheEpisodeCount, trimKeepsEpisodesFromTheStartOfLastMonth, trimJudgesTheWindowEdgeByTheExactInstant, trimSplitsTheCapBetweenAiredAndUpcomingEpisodes, trimGivesUnusedRoomToTheBusierSide, dateOnlyReleasesAreKept
    #[test]
    fn trim_keeps_window_sorted_caps_and_balances() {
        let now = now_ms();
        let day = CALENDAR_DAY_MS;
        let hour = HOUR_MS;
        let episodes = vec![
            episode(3, "2026-12-10T02:00:00Z"),
            episode(1, "2026-09-01T02:00:00Z"),
            episode(2, "2026-11-20T02:00:00Z"),
            episode(4, "not a date"),
        ];
        assert_eq!(
            trim_calendar_episodes(&episodes, now)
                .iter()
                .map(|e| e.episode)
                .collect::<Vec<_>>(),
            vec![2, 3]
        );
        let dup = vec![
            CalendarEpisode {
                video_id: "late".into(),
                ..episode(1, "2026-12-02T02:00:00Z")
            },
            CalendarEpisode {
                video_id: "early".into(),
                ..episode(1, "2026-12-01T02:00:00Z")
            },
        ];
        assert_eq!(
            trim_calendar_episodes(&dup, now)
                .iter()
                .map(|e| e.video_id.as_str())
                .collect::<Vec<_>>(),
            vec!["early"]
        );
        let many: Vec<CalendarEpisode> = (1..=200)
            .map(|i| episode(i, &iso_utc_timestamp(now + i64::from(i) * hour)))
            .collect();
        let trimmed = trim_calendar_episodes(&many, now);
        assert_eq!(trimmed.len(), CALENDAR_MAX_EPISODES);
        assert_eq!(trimmed[0].episode, 1);
        assert_eq!(
            trim_calendar_episodes(&[episode(1, "2026-10-01T02:00:00Z")], now)
                .iter()
                .map(|e| e.episode)
                .collect::<Vec<_>>(),
            vec![1]
        );
        let edge = vec![
            episode(1, "2026-09-28T23:00:00Z"),
            episode(2, "2026-09-29T03:00:00-10:00"),
            episode(3, "2026-09-27"),
        ];
        assert_eq!(
            trim_calendar_episodes(&edge, now)
                .iter()
                .map(|e| e.episode)
                .collect::<Vec<_>>(),
            vec![2]
        );
        let aired: Vec<CalendarEpisode> = (1..=80)
            .map(|i| episode(i, &iso_utc_timestamp(now - i64::from(81 - i) * hour)))
            .collect();
        let upcoming: Vec<CalendarEpisode> = (81..=160)
            .map(|i| episode(i, &iso_utc_timestamp(now + i64::from(i - 80) * hour)))
            .collect();
        let mut both = aired.clone();
        both.extend(upcoming.clone());
        let trimmed = trim_calendar_episodes(&both, now);
        assert_eq!(
            trimmed.iter().map(|e| e.episode).collect::<Vec<_>>(),
            (51..=110).collect::<Vec<_>>()
        );
        let mut mostly_upcoming: Vec<CalendarEpisode> = aired.iter().take(5).cloned().collect();
        mostly_upcoming
            .extend((6..=105).map(|i| episode(i, &iso_utc_timestamp(now + i64::from(i - 5) * hour))));
        assert_eq!(
            trim_calendar_episodes(&mostly_upcoming, now)
                .iter()
                .map(|e| e.episode)
                .collect::<Vec<_>>(),
            (1..=60).collect::<Vec<_>>()
        );
        let mut mostly_aired: Vec<CalendarEpisode> = (1..=100)
            .map(|i| episode(i, &iso_utc_timestamp(now - i64::from(101 - i) * hour)))
            .collect();
        mostly_aired
            .extend((101..=102).map(|i| episode(i, &iso_utc_timestamp(now + i64::from(i - 100) * hour))));
        assert_eq!(
            trim_calendar_episodes(&mostly_aired, now)
                .iter()
                .map(|e| e.episode)
                .collect::<Vec<_>>(),
            (43..=102).collect::<Vec<_>>()
        );
        assert_eq!(trim_calendar_episodes(&[episode(1, "2026-12-03")], now).len(), 1);
        let _ = day;
    }

    // CalendarPolicyTest: nextRefreshIsShortlyAfterTheNextEpisodeAirs, aFarUpcomingEpisodeIsRecheckedWithinAWeek, aShowThatJustAiredWithNothingAnnouncedIsRecheckedSoon, aShowThatAiredWeeksAgoIsRecheckedWeekly, aShowWithNoRecentEpisodesWaitsLongest, retriesBackOffAndCapAtADay, dueRulesRespectRefreshTimeAndRetryTime, rowsAreStaleAfterSixtyDaysWithoutAFetch
    #[test]
    fn refresh_retry_due_and_stale_rules() {
        let now = now_ms();
        let day = CALENDAR_DAY_MS;
        let airs = now + 2 * day;
        assert_eq!(
            next_calendar_refresh_at(&[episode(1, &iso_utc_timestamp(airs))], now, false),
            airs + CALENDAR_AFTER_AIR_MS
        );
        assert_eq!(
            next_calendar_refresh_at(&[episode(1, "2027-03-01T02:00:00Z")], now, false),
            now + CALENDAR_MAX_WAIT_MS
        );
        assert_eq!(
            next_calendar_refresh_at(&[episode(1, &iso_utc_timestamp(now - 3 * day))], now, false),
            now + CALENDAR_AIRING_RECHECK_MS
        );
        assert_eq!(
            next_calendar_refresh_at(&[episode(1, &iso_utc_timestamp(now - 30 * day))], now, false),
            now + CALENDAR_MAX_WAIT_MS
        );
        assert_eq!(
            next_calendar_refresh_at(&[], now, false),
            now + CALENDAR_IDLE_RECHECK_MS
        );
        assert_eq!(calendar_retry_at(1, now), now + 30 * 60_000);
        assert_eq!(calendar_retry_at(4, now), now + 4 * HOUR_MS);
        assert_eq!(calendar_retry_at(20, now), now + day);
        let fresh = series("a", now, now + HOUR_MS);
        let expired = series("a", now, now - 1);
        assert!(is_calendar_due(None, None, now));
        assert!(!is_calendar_due(Some(&fresh), None, now));
        assert!(is_calendar_due(Some(&expired), None, now));
        assert!(!is_calendar_due(Some(&expired), Some(now + HOUR_MS), now));
        assert!(is_calendar_due(Some(&expired), Some(now - 1), now));
        assert!(!is_calendar_due(None, Some(now + HOUR_MS), now));
        assert!(is_calendar_stale(
            &series("a", now - CALENDAR_STALE_MS - 1, now),
            now
        ));
        assert!(!is_calendar_stale(&series("a", now - day, now), now));
    }

    // CalendarSnapshotTest: foundSchedulesReplaceTheSeriesAndMarkItPending, scheduleWhoseEpisodesAllAiredLongAgoIsCheckedMonthlyAndOneWithoutDatesEveryTwoWeeks, failuresKeepTheSeriesAndCountRetries, remoteRowsWinOnlyWhenNewerAndAdvanceTheCursor, pullStartsShortlyBeforeTheCursor, pruningDropsStaleUntrackedSeriesOnly
    #[test]
    fn snapshot_results_failures_remote_prune_and_pull() {
        let now = now_ms();
        let target = CalendarTarget {
            content_id: "tt1".into(),
            content_type: "series".into(),
            name: "Target name".into(),
            poster: Some("poster".into()),
            background: Some("background".into()),
            logo: Some("logo".into()),
        };
        let schedule = EpisodeSchedule {
            name: Some("Show".into()),
            poster: None,
            background: Some("art".into()),
            logo: None,
            episodes: vec![CalendarEpisode {
                video_id: "tt1:1:1".into(),
                season: 1,
                episode: 1,
                title: None,
                released: "2026-12-03".into(),
                thumbnail: None,
            }],
        };
        let snapshot = calendar_snapshot_with_results(
            &CalendarSnapshot {
                retries: BTreeMap::from([(
                    "tt1".into(),
                    CalendarRetry {
                        failures: 2,
                        retry_at: now,
                    },
                )]),
                ..Default::default()
            },
            &[(target.clone(), EpisodeScheduleResult::Found(schedule))],
            now,
        );
        let s = snapshot.series.single().unwrap();
        assert_eq!(s.name, "Show");
        assert_eq!(s.poster.as_deref(), Some("poster"));
        assert_eq!(s.background.as_deref(), Some("art"));
        assert_eq!(snapshot.pending, BTreeSet::from(["tt1".into()]));
        assert!(snapshot.retries.is_empty());
        let ended = EpisodeSchedule {
            episodes: vec![CalendarEpisode {
                released: "2025-01-10".into(),
                ..episode(1, "2025-01-10")
            }],
            ..Default::default()
        };
        let ended_series = calendar_snapshot_with_results(
            &CalendarSnapshot::default(),
            &[(target.clone(), EpisodeScheduleResult::Found(ended))],
            now,
        );
        assert_eq!(
            ended_series.series[0].next_refresh_at,
            now + CALENDAR_ENDED_RECHECK_MS
        );
        let undated = calendar_snapshot_with_results(
            &CalendarSnapshot::default(),
            &[(
                target.clone(),
                EpisodeScheduleResult::Found(EpisodeSchedule::default()),
            )],
            now,
        );
        assert_eq!(undated.series[0].next_refresh_at, now + CALENDAR_IDLE_RECHECK_MS);
        let existing = series("tt1", now - 1, now - 1);
        let failed = calendar_snapshot_with_results(
            &calendar_snapshot_with_results(
                &CalendarSnapshot {
                    series: vec![existing.clone()],
                    ..Default::default()
                },
                &[(target.clone(), EpisodeScheduleResult::Failed)],
                now,
            ),
            &[(target, EpisodeScheduleResult::Failed)],
            now,
        );
        assert_eq!(failed.series, vec![existing]);
        assert_eq!(failed.retries["tt1"].failures, 2);
        assert!(failed.pending.is_empty());
        let local = CalendarSnapshot {
            series: vec![series("tt1", 200, 200), series("tt2", 200, 200)],
            pending: BTreeSet::from(["tt1".into(), "tt2".into()]),
            ..Default::default()
        };
        let remote = |id: &str, fetched: i64, updated: &str| CalendarRemoteSeries {
            content_id: id.into(),
            fetched_at: fetched,
            next_refresh_at: fetched,
            updated_at: updated.into(),
            ..Default::default()
        };
        let merged = calendar_snapshot_with_remote(
            &local,
            &[
                remote("tt1", 300, "2026-11-30T10:00:00.123456+00:00"),
                remote("tt2", 100, "2026-11-30T11:00:00+00:00"),
            ],
        );
        assert_eq!(
            merged
                .series
                .iter()
                .find(|s| s.content_id == "tt1")
                .unwrap()
                .fetched_at,
            300
        );
        assert_eq!(
            merged
                .series
                .iter()
                .find(|s| s.content_id == "tt2")
                .unwrap()
                .fetched_at,
            200
        );
        assert_eq!(merged.pending, BTreeSet::from(["tt2".into()]));
        assert_eq!(
            merged.cursor,
            parse_zoned_iso_date_time_to_epoch_ms("2026-11-30T11:00:00Z")
        );
        assert_eq!(calendar_pull_since(None), None);
        assert_eq!(
            calendar_pull_since(Some(now)).as_deref(),
            Some("2026-11-30T11:58:00.000Z")
        );
        let prune = CalendarSnapshot {
            series: vec![
                series("tracked", now - CALENDAR_STALE_MS - 1, now),
                series("recent", now, now),
                series("stale", now - CALENDAR_STALE_MS - 1, now),
            ],
            pending: BTreeSet::from(["stale".into(), "recent".into()]),
            retries: BTreeMap::from([(
                "gone".into(),
                CalendarRetry {
                    failures: 1,
                    retry_at: now,
                },
            )]),
            ..Default::default()
        };
        let pruned = calendar_snapshot_pruned(&prune, &HashSet::from(["tracked".into()]), now);
        assert_eq!(
            pruned
                .series
                .iter()
                .map(|s| s.content_id.as_str())
                .collect::<Vec<_>>(),
            vec!["tracked", "recent"]
        );
        assert_eq!(pruned.pending, BTreeSet::from(["recent".into()]));
        assert!(pruned.retries.is_empty());
    }

    trait Single<T> {
        fn single(self) -> Option<T>;
    }
    impl<T> Single<T> for Vec<T> {
        fn single(self) -> Option<T> {
            self.into_iter().next()
        }
    }

    // CalendarTargetsTest: recentProgressComesFirstThenLibraryByDateAdded, droppedSeriesAreLeftOutFromProgressAndLibrary, finishedEpisodesCountAsRecentlyWatched, simklStatusesOrderTheLibraryAndLeaveOutPausedAndDroppedSeries, skipsMoviesAndServerItemsAndFollowsOldProgressAfterTheLibrary, seriesOnlyOnReadOnlyMdbListListsAreNotFollowed, watchHistoryFillsThePlacesLeftAfterTheLibraryAndCompletedSeriesComeLast, sameSeriesUnderAnotherIdTakesOnePlace, seasonsSharingAnAmbiguousIdStaySeparateTargets, validSiblingIdsSkipTheAmbiguousMarkerAndAmbiguousSiblings, seriesIdIsReadFromKnownVideoIdNamespaces, seriesPastTheLimitStaysFollowedWhileAnEpisodeIsAnnounced, capsTheNumberOfTargets
    #[test]
    fn targets_order_filter_siblings_and_cap() {
        let now = 1_800_000_000_000_i64;
        let day = CALENDAR_DAY_MS;
        let mut progress = |id: &str, at: i64| {
            let mut e = WatchProgressEntry::new("series", id, "series", &format!("{id}:1:1"), id);
            e.last_position_ms = 1000;
            e.duration_ms = 2000;
            e.last_updated_epoch_ms = at;
            e
        };
        let watched = |id: &str, at: i64, kind: &str| WatchedItem {
            id: id.into(),
            kind: kind.into(),
            name: id.into(),
            marked_at_epoch_ms: at,
            ..WatchedItem::new(id, kind, id, Some(1), Some(1))
        };
        let lib = |id: &str, saved: i64, status: Option<&str>| LibraryItem {
            id: id.into(),
            kind: "series".into(),
            name: id.into(),
            saved_at_epoch_ms: saved,
            list_keys: status
                .map(|s| BTreeSet::from([s.to_string()]))
                .unwrap_or_default(),
            ..Default::default()
        };
        assert_eq!(
            calendar_targets(
                &[
                    lib("old", now - 30 * day, None),
                    lib("new", now - day, None),
                    lib("watched", now - 300 * day, None)
                ],
                &[
                    progress("watched", now - 2 * day),
                    progress("latest", now - day),
                    progress("latest", now - 5 * day)
                ],
                now,
                |_| false,
                &[],
                &HashMap::new(),
                &HashSet::new(),
                CALENDAR_MAX_TARGETS
            )
            .iter()
            .map(|t| t.content_id.as_str())
            .collect::<Vec<_>>(),
            vec!["latest", "watched", "new", "old"]
        );
        // `nuvioLibraryPausedAndDroppedSeriesAreLeftOut` (upstream PR #3061).
        let with_status = |id: &str, saved: i64, status| LibraryItem {
            status: Some(status),
            ..lib(id, saved, None)
        };
        assert_eq!(
            calendar_targets(
                &[
                    with_status("hold", now - day, TrackingListStatus::OnHold),
                    with_status("dropped", now - 2 * day, TrackingListStatus::Dropped),
                    with_status("watching", now - 3 * day, TrackingListStatus::Watching),
                    with_status("plan", now - 4 * day, TrackingListStatus::PlanToWatch),
                ],
                &[progress("dropped", now - day)],
                now,
                |_| false,
                &[],
                &HashMap::new(),
                &HashSet::new(),
                CALENDAR_MAX_TARGETS
            )
            .iter()
            .map(|t| t.content_id.as_str())
            .collect::<Vec<_>>(),
            vec!["watching", "plan"]
        );
        assert_eq!(
            calendar_targets(
                &[
                    lib("kept", now - 2 * day, None),
                    lib("dropped-library", now - day, None)
                ],
                &[
                    progress("dropped-progress", now - day),
                    progress("watching", now - 2 * day)
                ],
                now,
                |id| id == "dropped-library" || id == "dropped-progress",
                &[],
                &HashMap::new(),
                &HashSet::new(),
                CALENDAR_MAX_TARGETS
            )
            .iter()
            .map(|t| t.content_id.as_str())
            .collect::<Vec<_>>(),
            vec!["watching", "kept"]
        );
        assert_eq!(
            calendar_targets(
                &[lib("library", now - day, None)],
                &[progress("paused", now - 3 * day)],
                now,
                |_| false,
                &[
                    watched("finished", now - day, "series"),
                    watched("long-ago", now - 200 * day, "series"),
                    watched("movie", now - day, "movie")
                ],
                &HashMap::new(),
                &HashSet::new(),
                CALENDAR_MAX_TARGETS
            )
            .iter()
            .map(|t| t.content_id.as_str())
            .collect::<Vec<_>>(),
            vec!["finished", "paused", "library", "long-ago"]
        );
        let statuses = [
            lib("completed", now - day, Some("simkl:status:completed")),
            lib("plan", now - 2 * day, Some("simkl:status:plantowatch")),
            lib("hold", now - 3 * day, Some("simkl:status:hold")),
            lib("dropped", now - 4 * day, Some("simkl:status:dropped")),
            lib("watching", now - 6 * day, Some("simkl:status:watching")),
            lib("plain", now - 5 * day, None),
        ];
        assert_eq!(
            calendar_targets(
                &statuses,
                &[progress("dropped", now - day)],
                now,
                |_| false,
                &[],
                &HashMap::new(),
                &HashSet::new(),
                CALENDAR_MAX_TARGETS
            )
            .iter()
            .map(|t| t.content_id.as_str())
            .collect::<Vec<_>>(),
            vec!["watching", "plain", "plan", "completed"]
        );
        let targets_history = calendar_targets(
            &[
                lib("completed", now - day, Some("simkl:status:completed")),
                lib("plain", now - 2 * day, None),
                lib("paused", now - 3 * day, Some("simkl:status:hold")),
            ],
            &[
                progress("older", now - 300 * day),
                progress("paused", now - 200 * day),
            ],
            now,
            |_| false,
            &[watched("between-seasons", now - 120 * day, "series")],
            &HashMap::new(),
            &HashSet::new(),
            CALENDAR_MAX_TARGETS,
        );
        assert_eq!(
            targets_history
                .iter()
                .map(|t| t.content_id.as_str())
                .collect::<Vec<_>>(),
            vec!["plain", "between-seasons", "older", "completed"]
        );
        let mut movie = lib("movie", now, None);
        movie.kind = "movie".into();
        let mut tv = lib("tv", now, None);
        tv.kind = "tv".into();
        assert_eq!(
            calendar_targets(
                &[movie, lib("srv1:abc:item", now, None), tv],
                &[progress("stale", now - 91 * day)],
                now,
                |_| false,
                &[],
                &HashMap::new(),
                &HashSet::new(),
                CALENDAR_MAX_TARGETS
            )
            .iter()
            .map(|t| t.content_id.as_str())
            .collect::<Vec<_>>(),
            vec!["tv", "stale"]
        );
        let mut lists = vec![
            lib("dynamic", now, None),
            lib("external", now, None),
            lib("liked", now, None),
            lib("own-list", now, None),
            lib("watchlist", now, None),
        ];
        lists[0].list_keys = BTreeSet::from(["mdblist:dynamic:1".into()]);
        lists[1].list_keys = BTreeSet::from(["mdblist:external:2".into()]);
        lists[2].list_keys = BTreeSet::from(["mdblist:liked:3".into()]);
        lists[3].list_keys = BTreeSet::from(["mdblist:liked:3".into(), "mdblist:list:4".into()]);
        lists[4].list_keys = BTreeSet::from(["mdblist:watchlist".into()]);
        assert_eq!(
            calendar_targets(
                &lists,
                &[],
                now,
                |_| false,
                &[],
                &HashMap::new(),
                &HashSet::new(),
                CALENDAR_MAX_TARGETS
            )
            .iter()
            .map(|t| t.content_id.as_str())
            .collect::<Vec<_>>(),
            vec!["own-list", "watchlist"]
        );
        let siblings = HashMap::from([
            (
                "tt1".to_string(),
                HashSet::from(["tmdb:1".into(), "kitsu:1".into()]),
            ),
            (
                "kitsu:1".to_string(),
                HashSet::from(["tt1".into(), "tmdb:1".into()]),
            ),
        ]);
        assert_eq!(
            calendar_targets(
                &[lib("tt1", now - day, None), lib("tmdb:1", now - 2 * day, None)],
                &[progress("kitsu:1", now - day)],
                now,
                |_| false,
                &[],
                &siblings,
                &HashSet::new(),
                CALENDAR_MAX_TARGETS
            )
            .iter()
            .map(|t| t.content_id.as_str())
            .collect::<Vec<_>>(),
            vec!["kitsu:1"]
        );
        let amb = HashMap::from([
            (
                "tt-anthology".to_string(),
                HashSet::from(["__ambiguous__".into()]),
            ),
            (
                "tmdb:1".to_string(),
                HashSet::from(["tt-anthology".into(), "trakt:1".into()]),
            ),
            (
                "tmdb:2".to_string(),
                HashSet::from(["tt-anthology".into(), "trakt:2".into()]),
            ),
        ]);
        assert_eq!(
            calendar_targets(
                &[lib("tmdb:1", now - day, None), lib("tmdb:2", now - 2 * day, None)],
                &[],
                now,
                |_| false,
                &[],
                &amb,
                &HashSet::new(),
                CALENDAR_MAX_TARGETS
            )
            .iter()
            .map(|t| t.content_id.as_str())
            .collect::<Vec<_>>(),
            vec!["tmdb:1", "tmdb:2"]
        );
        assert_eq!(
            valid_sibling_ids(&amb, "tt-anthology"),
            HashSet::from(["tt-anthology".into()])
        );
        assert_eq!(
            valid_sibling_ids(&amb, "tmdb:1"),
            HashSet::from(["tmdb:1".into(), "trakt:1".into()])
        );
        assert_eq!(
            valid_sibling_ids(&HashMap::new(), "tt-other"),
            HashSet::from(["tt-other".into()])
        );
        assert_eq!(video_series_id("tt7441658:1:2").as_deref(), Some("tt7441658"));
        assert_eq!(video_series_id("kitsu:13209:42").as_deref(), Some("kitsu:13209"));
        assert_eq!(video_series_id("custom:abc:1"), None);
        let libs: Vec<LibraryItem> = (1..=5)
            .map(|i| lib(&format!("tt{i}"), now - i64::from(i), None))
            .collect();
        let sib = HashMap::from([("tt5".to_string(), HashSet::from(["kitsu:5".into()]))]);
        assert_eq!(
            calendar_targets(
                &libs,
                &[],
                now,
                |_| false,
                &[],
                &sib,
                &HashSet::from(["tt4".into(), "kitsu:5".into()]),
                2
            )
            .iter()
            .map(|t| t.content_id.as_str())
            .collect::<Vec<_>>(),
            vec!["tt1", "tt2", "tt4", "tt5"]
        );
        let many: Vec<LibraryItem> = (1..=200)
            .map(|i| lib(&format!("tt{i}"), now - i64::from(i), None))
            .collect();
        let capped = calendar_targets(
            &many,
            &[],
            now,
            |_| false,
            &[],
            &HashMap::new(),
            &HashSet::new(),
            CALENDAR_MAX_TARGETS,
        );
        assert_eq!(capped.len(), CALENDAR_MAX_TARGETS);
        assert_eq!(capped[0].content_id, "tt1");
        let _ = &mut progress;
    }

    // CalendarPremieresTest: onlyNeverWatchedRecentLibrarySeriesAreCandidates, newestLibraryAdditionsWinWhenThereAreMoreCandidatesThanTheLimit, seriesWatchedUnderAVideoIdOfAnotherNamespaceIsNotACandidate, progressUnderAnAmbiguousIdDoesNotHideOtherSeasons, releaseStartYearIsReadFromTheFirstYearInTheReleaseInfo, seriesIsCheckedUntilItsPremiereIsOlderThanTheWindow
    #[test]
    fn premiere_candidates_and_checks() {
        let now = parse_episode_release_epoch_ms_in(Some("2026-12-02T12:00:00.000Z"), &SystemZone).unwrap();
        let lib =
            |id: &str, kind: &str, release: Option<&str>, saved: i64, keys: BTreeSet<String>| LibraryItem {
                id: id.into(),
                kind: kind.into(),
                name: id.into(),
                release_info: release.map(str::to_string),
                list_keys: keys,
                saved_at_epoch_ms: saved,
                ..Default::default()
            };
        let mut old = lib("old", "series", Some("2019-2023"), 0, BTreeSet::new());
        old.release_info = Some("2019-2023".into());
        let mut simkl = lib("simkl-dropped", "series", None, 0, BTreeSet::new());
        simkl.list_keys = BTreeSet::from(["simkl:status:dropped".into()]);
        let mut dyn_list = lib("dynamic-list", "series", None, 0, BTreeSet::new());
        dyn_list.list_keys = BTreeSet::from(["mdblist:dynamic:1".into()]);
        let amb_siblings = HashMap::from([
            (
                "tt-anthology".to_string(),
                HashSet::from(["__ambiguous__".into()]),
            ),
            (
                "tmdb:2".to_string(),
                HashSet::from(["tt-anthology".into(), "trakt:2".into()]),
            ),
        ]);
        assert_eq!(
            calendar_premiere_candidates(
                &[lib("tmdb:2", "series", None, 0, BTreeSet::new())],
                &HashSet::from(["tt-anthology".into()]),
                &HashSet::new(),
                &HashSet::new(),
                &amb_siblings,
                |_| false,
                2026,
                50
            )
            .iter()
            .map(|c| c.content_id.as_str())
            .collect::<Vec<_>>(),
            vec!["tmdb:2"]
        );
        assert_eq!(release_start_year(Some("2019-2023")), Some(2019));
        assert_eq!(release_start_year(Some("2026")), Some(2026));
        assert_eq!(release_start_year(None), None);
        assert_eq!(release_start_year(Some("TBA")), None);
        let library = vec![
            lib("new", "series", None, 0, BTreeSet::new()),
            lib("announced", "series", Some("2027"), 0, BTreeSet::new()),
            lib("last-year", "series", Some("2025-"), 0, BTreeSet::new()),
            old,
            lib("in-progress", "series", None, 0, BTreeSet::new()),
            lib("watched-sibling", "series", None, 0, BTreeSet::new()),
            lib("watched", "series", None, 0, BTreeSet::new()),
            lib("dropped", "series", None, 0, BTreeSet::new()),
            simkl,
            dyn_list,
            lib("movie", "movie", None, 0, BTreeSet::new()),
            lib("srv1:connection:item", "series", None, 0, BTreeSet::new()),
        ];
        let siblings = HashMap::from([("watched-sibling".to_string(), HashSet::from(["tmdb:7".into()]))]);
        let candidates = calendar_premiere_candidates(
            &library,
            &HashSet::from(["in-progress".into()]),
            &HashSet::new(),
            &HashSet::from(["tmdb:7".into(), "watched".into()]),
            &siblings,
            |id| id == "dropped",
            2026,
            CALENDAR_MAX_PREMIERE_CANDIDATES,
        );
        assert_eq!(
            candidates
                .iter()
                .map(|c| c.content_id.as_str())
                .collect::<Vec<_>>(),
            vec!["new", "announced", "last-year"]
        );
        let newest = calendar_premiere_candidates(
            &[
                lib("first", "series", None, 10, BTreeSet::new()),
                lib("third", "series", None, 30, BTreeSet::new()),
                lib("second", "series", None, 20, BTreeSet::new()),
            ],
            &HashSet::new(),
            &HashSet::new(),
            &HashSet::new(),
            &HashMap::new(),
            |_| false,
            2026,
            2,
        );
        assert_eq!(
            newest.iter().map(|c| c.content_id.as_str()).collect::<Vec<_>>(),
            vec!["third", "second"]
        );
        let kitsu = calendar_premiere_candidates(
            &[
                lib("kitsu:13209", "series", None, 0, BTreeSet::new()),
                lib("kitsu:500", "series", None, 0, BTreeSet::new()),
            ],
            &HashSet::from(["tt7441658".into()]),
            &HashSet::from(["tt7441658".into(), "kitsu:13209".into()]),
            &HashSet::new(),
            &HashMap::new(),
            |_| false,
            2026,
            50,
        );
        assert_eq!(
            kitsu.iter().map(|c| c.content_id.as_str()).collect::<Vec<_>>(),
            vec!["kitsu:500"]
        );
        assert!(needs_premiere_check(None, now));
        let mk = |eps: Vec<CalendarEpisode>| CalendarSeries {
            content_id: "show".into(),
            episodes: eps,
            fetched_at: now - CALENDAR_DAY_MS,
            next_refresh_at: now + CALENDAR_DAY_MS,
            ..Default::default()
        };
        assert!(needs_premiere_check(Some(&mk(vec![])), now));
        assert!(needs_premiere_check(
            Some(&mk(vec![CalendarEpisode {
                season: 1,
                episode: 1,
                ..episode(1, "2026-12-09")
            }])),
            now
        ));
        assert!(needs_premiere_check(
            Some(&mk(vec![CalendarEpisode {
                season: 1,
                episode: 1,
                ..episode(1, "2026-11-28")
            }])),
            now
        ));
        assert!(!needs_premiere_check(
            Some(&mk(vec![CalendarEpisode {
                season: 1,
                episode: 1,
                ..episode(1, "2026-11-20")
            }])),
            now
        ));
        assert!(!needs_premiere_check(
            Some(&mk(vec![CalendarEpisode {
                season: 1,
                episode: 8,
                ..episode(8, "2026-11-30")
            }])),
            now
        ));
        let _ = is_series_library_type;
    }
}
