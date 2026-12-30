//! `MdbListSyncModels.kt`, `MdbListResponseValues.kt`, `MdbListSyncDecoders.kt`,
//! `MdbListWatchedDecoder.kt`, `MdbListUserRatingDecoder.kt`, `MdbListMediaIndex.kt`,
//! `MdbListSyncEngine.kt` and `MdbListSyncRemote.kt` at `upstream/Dev` @ `3bc13a527`: the stored
//! sync snapshot, the strict response decoders and the incremental synchronization.

use super::api::MdbListApiClient;
use super::auth::MdbListAuthScope;
use super::http::{MdbListError, MdbListHttpEngine};
use super::library_models::MdbListLibrarySnapshot;
use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::sync::LazyLock;

type Json = Map<String, Value>;

/// `MdbListIds`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct MdbListIds {
    pub imdb: Option<String>,
    pub tmdb: Option<i64>,
    pub tvdb: Option<i64>,
    pub trakt: Option<i64>,
    pub mdblist: Option<String>,
}

impl MdbListIds {
    /// `key`, or `None` where upstream throws `MdbListDecodingException`.
    pub fn key_opt(&self) -> Option<String> {
        self.mdblist
            .as_ref()
            .map(|value| format!("mdblist:{value}"))
            .or_else(|| self.imdb.clone())
            .or_else(|| self.tmdb.map(|value| format!("tmdb:{value}")))
            .or_else(|| self.tvdb.map(|value| format!("tvdb:{value}")))
            .or_else(|| self.trakt.map(|value| format!("trakt:{value}")))
    }

    /// `key`: decoded and resolved ids always carry one.
    pub fn key(&self) -> String {
        self.key_opt().unwrap_or_default()
    }

    /// `contentId`.
    pub fn content_id(&self) -> String {
        self.imdb
            .clone()
            .or_else(|| self.tmdb.map(|value| format!("tmdb:{value}")))
            .or_else(|| self.tvdb.map(|value| format!("tvdb:{value}")))
            .or_else(|| self.trakt.map(|value| format!("trakt:{value}")))
            .unwrap_or_else(|| self.key())
    }

    pub fn matches(&self, other: &MdbListIds) -> bool {
        (self.mdblist.is_some() && self.mdblist == other.mdblist)
            || (self.imdb.is_some() && self.imdb == other.imdb)
            || (self.tmdb.is_some() && self.tmdb == other.tmdb)
            || (self.tvdb.is_some() && self.tvdb == other.tvdb)
            || (self.trakt.is_some() && self.trakt == other.trakt)
    }

    pub fn merged(&self, other: &MdbListIds) -> MdbListIds {
        MdbListIds {
            imdb: self.imdb.clone().or_else(|| other.imdb.clone()),
            tmdb: self.tmdb.or(other.tmdb),
            tvdb: self.tvdb.or(other.tvdb),
            trakt: self.trakt.or(other.trakt),
            mdblist: self.mdblist.clone().or_else(|| other.mdblist.clone()),
        }
    }

    /// `aliases` (insertion ordered).
    pub fn aliases(&self) -> IndexSet<String> {
        let mut aliases = IndexSet::new();
        if let Some(imdb) = &self.imdb {
            aliases.insert(imdb.clone());
            aliases.insert(format!("imdb:{imdb}"));
        }
        if let Some(tmdb) = self.tmdb {
            aliases.insert(format!("tmdb:{tmdb}"));
        }
        if let Some(tvdb) = self.tvdb {
            aliases.insert(format!("tvdb:{tvdb}"));
        }
        if let Some(trakt) = self.trakt {
            aliases.insert(format!("trakt:{trakt}"));
        }
        if let Some(mdblist) = &self.mdblist {
            aliases.insert(format!("mdblist:{mdblist}"));
        }
        aliases
    }

    /// `requestIds`.
    pub fn request_ids(&self) -> Value {
        let mut ids = Json::new();
        if let Some(imdb) = &self.imdb {
            ids.insert("imdb".into(), Value::from(imdb.clone()));
        }
        if let Some(tmdb) = self.tmdb {
            ids.insert("tmdb".into(), Value::from(tmdb));
        }
        if let Some(tvdb) = self.tvdb {
            ids.insert("tvdb".into(), Value::from(tvdb));
        }
        if let Some(trakt) = self.trakt {
            ids.insert("trakt".into(), Value::from(trakt));
        }
        if let Some(mdblist) = &self.mdblist {
            ids.insert("mdblist".into(), Value::from(mdblist.clone()));
        }
        Value::Object(ids)
    }
}

/// `MdbListMedia`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListMedia {
    pub ids: MdbListIds,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub backdrop: Option<String>,
    #[serde(default)]
    pub runtime_minutes: Option<i32>,
}

impl MdbListMedia {
    pub fn of(ids: MdbListIds) -> Self {
        Self {
            ids,
            ..Self::default()
        }
    }

    pub fn merged(&self, other: &MdbListMedia) -> MdbListMedia {
        MdbListMedia {
            ids: self.ids.merged(&other.ids),
            title: self.title.clone().or_else(|| other.title.clone()),
            year: self.year.or(other.year),
            poster: self.poster.clone().or_else(|| other.poster.clone()),
            backdrop: self.backdrop.clone().or_else(|| other.backdrop.clone()),
            runtime_minutes: self.runtime_minutes.or(other.runtime_minutes),
        }
    }
}

/// `MdbListItemType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MdbListItemType {
    Movie,
    Show,
    Season,
    Episode,
}

impl MdbListItemType {
    pub const ENTRIES: [MdbListItemType; 4] = [Self::Movie, Self::Show, Self::Season, Self::Episode];

    pub fn name(self) -> &'static str {
        match self {
            Self::Movie => "MOVIE",
            Self::Show => "SHOW",
            Self::Season => "SEASON",
            Self::Episode => "EPISODE",
        }
    }

    pub fn lower(self) -> &'static str {
        match self {
            Self::Movie => "movie",
            Self::Show => "show",
            Self::Season => "season",
            Self::Episode => "episode",
        }
    }

    /// `contentType`.
    pub fn content_type(self) -> &'static str {
        if self == Self::Movie { "movie" } else { "series" }
    }
}

/// `MdbListWatchedRecord`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListWatchedRecord {
    #[serde(rename = "type")]
    pub kind: MdbListItemType,
    pub media: MdbListMedia,
    pub watched_at: String,
    #[serde(default)]
    pub season: Option<i32>,
    #[serde(default)]
    pub episode: Option<i32>,
    #[serde(default)]
    pub episode_title: Option<String>,
    #[serde(default)]
    pub episode_tmdb_id: Option<i64>,
    #[serde(default)]
    pub episode_tvdb_id: Option<i64>,
}

fn coordinates_key(
    kind: MdbListItemType,
    ids: &MdbListIds,
    season: Option<i32>,
    episode: Option<i32>,
) -> String {
    format!(
        "{}:{}:{}:{}",
        kind.name(),
        ids.key(),
        season.unwrap_or(-1),
        episode.unwrap_or(-1)
    )
}

impl MdbListWatchedRecord {
    pub fn key(&self) -> String {
        coordinates_key(self.kind, &self.media.ids, self.season, self.episode)
    }
}

/// `MdbListPlayback`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListPlayback {
    pub id: Option<i64>,
    #[serde(rename = "type")]
    pub kind: MdbListItemType,
    pub media: MdbListMedia,
    pub progress: f32,
    pub updated_at: String,
    #[serde(default)]
    pub season: Option<i32>,
    #[serde(default)]
    pub episode: Option<i32>,
    #[serde(default)]
    pub episode_title: Option<String>,
    #[serde(default)]
    pub episode_tmdb_id: Option<i64>,
    #[serde(default)]
    pub episode_tvdb_id: Option<i64>,
    #[serde(default)]
    pub runtime_minutes: Option<i32>,
}

/// `MdbListRatingRecord`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListRatingRecord {
    #[serde(rename = "type")]
    pub kind: MdbListItemType,
    pub media: MdbListMedia,
    pub rating: f64,
    pub rated_at: String,
    #[serde(default)]
    pub season: Option<i32>,
    #[serde(default)]
    pub episode: Option<i32>,
    #[serde(default)]
    pub episode_tmdb_id: Option<i64>,
    #[serde(default)]
    pub episode_tvdb_id: Option<i64>,
}

/// `MdbListDroppedRecord`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MdbListDroppedRecord {
    pub ids: MdbListIds,
    #[serde(default)]
    pub season: Option<i32>,
}

/// `MdbListActivities`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListActivities {
    pub values: IndexMap<String, Option<String>>,
    pub server_time: String,
}

impl MdbListActivities {
    pub fn watched_changed(&self, previous: &MdbListActivities) -> bool {
        self.changed(previous, |key| key.contains("watched") || key == "journal_at")
    }

    pub fn playback_changed(&self, previous: &MdbListActivities) -> bool {
        self.changed(previous, |key| key.contains("paused"))
    }

    pub fn dropped_changed(&self, previous: &MdbListActivities) -> bool {
        self.changed(previous, |key| key.contains("dropped"))
    }

    pub fn ratings_changed(&self, previous: &MdbListActivities) -> bool {
        self.changed(previous, |key| key == "rated_at" || key == "journal_at")
    }

    fn changed(&self, previous: &MdbListActivities, includes: impl Fn(&str) -> bool) -> bool {
        self.values
            .keys()
            .chain(previous.values.keys())
            .filter(|key| includes(key))
            .any(|key| self.values.get(key).cloned().flatten() != previous.values.get(key).cloned().flatten())
    }
}

/// `MdbListJournalRecord`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdbListJournalRecord {
    pub kind: MdbListItemType,
    pub ids: MdbListIds,
    pub removed: bool,
    pub action_at: String,
    pub watched_at: Option<String>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub episode_tmdb_id: Option<i64>,
    pub episode_tvdb_id: Option<i64>,
}

/// `MdbListPage`.
#[derive(Debug, Clone, PartialEq)]
pub struct MdbListPage<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
    pub next_offset: Option<i32>,
    pub server_time: Option<String>,
    pub requires_full_sync: bool,
}

impl<T> MdbListPage<T> {
    pub fn of(items: Vec<T>) -> Self {
        Self {
            items,
            next_cursor: None,
            next_offset: None,
            server_time: None,
            requires_full_sync: false,
        }
    }
}

/// `MdbListSyncBucket`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MdbListSyncBucket {
    Watched,
    Playback,
    Dropped,
    Ratings,
}

/// `MdbListSyncSnapshot` (stored with `encodeDefaults`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListSyncSnapshot {
    pub account_id: i64,
    #[serde(default)]
    pub watched: Vec<MdbListWatchedRecord>,
    #[serde(default)]
    pub playback: Vec<MdbListPlayback>,
    #[serde(default)]
    pub dropped: Vec<MdbListDroppedRecord>,
    #[serde(default)]
    pub activities: Option<MdbListActivities>,
    #[serde(default)]
    pub watermark: Option<String>,
    #[serde(default)]
    pub checked_at_epoch_ms: Option<i64>,
    #[serde(default)]
    pub is_initialized: bool,
    #[serde(default)]
    pub invalidated_buckets: BTreeSet<MdbListSyncBucket>,
    #[serde(default)]
    pub library: Option<MdbListLibrarySnapshot>,
    #[serde(default)]
    pub ratings: Option<Vec<MdbListRatingRecord>>,
}

impl MdbListSyncSnapshot {
    pub fn new(account_id: i64) -> Self {
        Self {
            account_id,
            watched: Vec::new(),
            playback: Vec::new(),
            dropped: Vec::new(),
            activities: None,
            watermark: None,
            checked_at_epoch_ms: None,
            is_initialized: false,
            invalidated_buckets: BTreeSet::new(),
            library: None,
            ratings: None,
        }
    }
}

// ---- `MdbListResponseValues` ----

fn decoding<T>() -> Result<T, MdbListError> {
    Err(MdbListError::Decoding)
}

/// `mdbListResponseElement`.
pub fn response_element(body: &str) -> Result<Value, MdbListError> {
    serde_json::from_str(body).map_err(|_| MdbListError::Decoding)
}

/// `JsonElement.objectValue()`.
pub fn object_value(value: &Value) -> Result<&Json, MdbListError> {
    value.as_object().ok_or(MdbListError::Decoding)
}

/// `JsonObject.objectValue(name)`.
pub fn child_object<'a>(value: &'a Json, name: &str) -> Result<Option<&'a Json>, MdbListError> {
    match value.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(object)) => Ok(Some(object)),
        Some(_) => decoding(),
    }
}

/// `JsonObject.arrayValue(name)`.
pub fn array_value<'a>(value: &'a Json, name: &str) -> Result<&'a [Value], MdbListError> {
    match value.get(name) {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => decoding(),
    }
}

fn primitive_content(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// `JsonObject.text(names)`: the first non-blank primitive, trimmed.
pub fn text(value: &Json, names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        value
            .get(*name)
            .and_then(primitive_content)
            .map(|content| content.trim().to_string())
            .filter(|content| !content.is_empty())
    })
}

/// `JsonObject.number(names)`.
pub fn number(value: &Json, names: &[&str]) -> Option<i64> {
    text(value, names)?.parse().ok()
}

/// `JsonObject.integer(names)`.
pub fn integer(value: &Json, names: &[&str]) -> Option<i32> {
    number(value, names).and_then(|value| i32::try_from(value).ok())
}

/// `JsonObject.flag(name)` (`booleanOrNull`).
pub fn flag(value: &Json, name: &str) -> Option<bool> {
    match value.get(name)? {
        Value::Bool(flag) => Some(*flag),
        Value::String(text) => match text.as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

static LOCAL_TIMESTAMP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(\d{4}-\d{2}-\d{2}) (\d{2}:\d{2}:\d{2})(?:\.(\d{1,9}))?$").expect("regex")
});

/// `mdbListTimestamp`: an ISO instant, or `yyyy-MM-dd HH:mm:ss[.f]` read as UTC.
pub fn mdblist_timestamp(value: &str) -> Result<i64, MdbListError> {
    if value.trim() == value
        && let Some(epoch_ms) = nuvio_core::release_date::parse_zoned_iso_date_time_to_epoch_ms(value)
    {
        return Ok(epoch_ms);
    }
    let captures = LOCAL_TIMESTAMP
        .captures(value.trim())
        .ok_or(MdbListError::Decoding)?;
    let fraction = captures.get(3).map(|fraction| fraction.as_str()).unwrap_or("");
    let fraction = if fraction.is_empty() {
        String::new()
    } else {
        format!(".{fraction:0<9}")
    };
    let instant = format!("{}T{}{}Z", &captures[1], &captures[2], fraction);
    nuvio_core::release_date::parse_zoned_iso_date_time_to_epoch_ms(&instant).ok_or(MdbListError::Decoding)
}

/// `Instant.fromEpochMilliseconds(ms).toString()`.
pub fn instant_string(epoch_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(epoch_ms)
        .map(|date| {
            if epoch_ms.rem_euclid(1_000) == 0 {
                date.format("%Y-%m-%dT%H:%M:%SZ").to_string()
            } else {
                date.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
            }
        })
        .unwrap_or_default()
}

/// `JsonObject.timestamp(names)`: a present value must parse.
pub fn timestamp(value: &Json, names: &[&str]) -> Result<Option<String>, MdbListError> {
    match text(value, names) {
        Some(text) => {
            mdblist_timestamp(&text)?;
            Ok(Some(text))
        }
        None => Ok(None),
    }
}

static IMDB_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^tt[0-9]+$").expect("regex"));

/// `decodeMdbListIds`.
pub fn decode_ids(value: &Json) -> Result<MdbListIds, MdbListError> {
    let ids = child_object(value, "ids")?.unwrap_or(value);
    let decoded = MdbListIds {
        imdb: text(ids, &["imdb", "imdbid"]).filter(|imdb| IMDB_ID.is_match(imdb)),
        tmdb: number(ids, &["tmdb", "tmdbid"]).filter(|id| *id > 0),
        tvdb: number(ids, &["tvdb", "tvdbid"]).filter(|id| *id > 0),
        trakt: number(ids, &["trakt", "traktid"]).filter(|id| *id > 0),
        mdblist: text(ids, &["mdblist"]),
    };
    decoded.key_opt().ok_or(MdbListError::Decoding)?;
    Ok(decoded)
}

/// `decodeMdbListMedia`.
pub fn decode_media(value: &Json) -> Result<MdbListMedia, MdbListError> {
    Ok(MdbListMedia {
        ids: decode_ids(value)?,
        title: text(value, &["title", "name"]),
        year: integer(value, &["year"]),
        poster: image_url(text(value, &["poster"]).as_deref(), "w500"),
        backdrop: image_url(text(value, &["backdrop", "background"]).as_deref(), "w1280"),
        runtime_minutes: number(value, &["runtime"])
            .filter(|minutes| (1..=i64::from(i32::MAX)).contains(minutes))
            .map(|minutes| minutes as i32),
    })
}

/// `mdbListImageUrl`.
pub fn image_url(value: Option<&str>, size: &str) -> Option<String> {
    let value = value?;
    if value.starts_with("https://") || value.starts_with("http://") {
        Some(value.to_string())
    } else if value.starts_with('/') && !value.starts_with("//") {
        Some(format!("https://image.tmdb.org/t/p/{size}{value}"))
    } else {
        None
    }
}

/// `mdbListPage`.
pub fn page<T>(value: &Json, items: Vec<T>) -> Result<MdbListPage<T>, MdbListError> {
    let pagination = child_object(value, "pagination")?.unwrap_or(value);
    let cursor = text(pagination, &["next_cursor"]);
    let offset = number(pagination, &["offset"]);
    let limit = number(pagination, &["limit"]);
    let total = number(pagination, &["total"]);
    let has_more = flag(pagination, "has_more").unwrap_or(match (offset, limit, total) {
        (Some(offset), Some(limit), Some(total)) => offset + limit < total,
        _ => false,
    });
    let next_offset = if has_more && cursor.is_none() {
        match (offset, limit) {
            (Some(offset), Some(limit))
                if offset >= 0 && limit >= 1 && offset + limit <= i64::from(i32::MAX) =>
            {
                Some((offset + limit) as i32)
            }
            _ => return decoding(),
        }
    } else {
        None
    };
    Ok(MdbListPage {
        items,
        next_cursor: cursor,
        next_offset,
        server_time: timestamp(value, &["server_time"])?,
        requires_full_sync: false,
    })
}

// ---- `MdbListSyncDecoders` ----

/// `decodeMdbListActivities`.
pub fn decode_activities(body: &str) -> Result<MdbListActivities, MdbListError> {
    let element = response_element(body)?;
    let payload = object_value(&element)?;
    let server_time = timestamp(payload, &["server_time"])?.ok_or(MdbListError::Decoding)?;
    if !["watched_at", "episode_watched_at", "journal_at"]
        .iter()
        .any(|key| payload.contains_key(*key))
    {
        return decoding();
    }
    let mut values = IndexMap::new();
    for key in payload.keys().filter(|key| key.ends_with("_at")) {
        values.insert(key.clone(), timestamp(payload, &[key])?);
    }
    Ok(MdbListActivities { values, server_time })
}

fn episode_coordinates_valid(kind: MdbListItemType, season: Option<i32>, episode: Option<i32>) -> bool {
    if matches!(kind, MdbListItemType::Season | MdbListItemType::Episode)
        && !season.is_some_and(|season| season >= 0)
    {
        return false;
    }
    !(kind == MdbListItemType::Episode && !episode.is_some_and(|episode| episode >= 1))
}

/// `decodeMdbListPlayback`.
pub fn decode_playback(body: &str) -> Result<Vec<MdbListPlayback>, MdbListError> {
    let element = response_element(body)?;
    let Value::Array(items) = &element else {
        return decoding();
    };
    items
        .iter()
        .map(|item| {
            let row = object_value(item)?;
            let kind = match text(row, &["type"]).as_deref() {
                Some("movie") => MdbListItemType::Movie,
                Some("episode") => MdbListItemType::Episode,
                _ => return decoding(),
            };
            let episode = child_object(row, "episode")?;
            let parent = match child_object(
                row,
                if kind == MdbListItemType::Movie {
                    "movie"
                } else {
                    "show"
                },
            )? {
                Some(parent) => parent,
                None => match episode {
                    Some(episode) => child_object(episode, "show")?.ok_or(MdbListError::Decoding)?,
                    None => return decoding(),
                },
            };
            let media = decode_media(parent)?;
            let progress = text(row, &["progress"])
                .and_then(|value| value.parse::<f32>().ok())
                .filter(|value| value.is_finite() && (0.0..=100.0).contains(value))
                .ok_or(MdbListError::Decoding)?;
            let updated_at = timestamp(row, &["paused_at", "updated_at"])?.ok_or(MdbListError::Decoding)?;
            let season = episode.and_then(|episode| integer(episode, &["season"]));
            let episode_number = episode.and_then(|episode| integer(episode, &["number", "episode"]));
            if kind == MdbListItemType::Episode
                && (!season.is_some_and(|season| season >= 0)
                    || !episode_number.is_some_and(|number| number >= 1))
            {
                return decoding();
            }
            let episode_ids = match episode {
                Some(episode) => child_object(episode, "ids")?,
                None => None,
            };
            Ok(MdbListPlayback {
                id: Some(
                    number_of(row, "id")
                        .filter(|id| *id > 0)
                        .ok_or(MdbListError::Decoding)?,
                ),
                kind,
                media,
                progress,
                updated_at,
                season,
                episode: episode_number,
                episode_title: episode.and_then(|episode| text(episode, &["title", "name"])),
                episode_tmdb_id: episode_ids.and_then(|ids| number(ids, &["tmdb", "tmdbid"])),
                episode_tvdb_id: episode_ids.and_then(|ids| number(ids, &["tvdb", "tvdbid"])),
                runtime_minutes: integer(row, &["runtime"]).filter(|runtime| *runtime > 0),
            })
        })
        .collect()
}

fn number_of(value: &Json, name: &str) -> Option<i64> {
    number(value, &[name])
}

/// `decodeMdbListDropped`.
pub fn decode_dropped(body: &str, seasons: bool) -> Result<MdbListPage<MdbListDroppedRecord>, MdbListError> {
    let element = response_element(body)?;
    let payload = object_value(&element)?;
    let name = if seasons { "season" } else { "show" };
    if !payload.contains_key(&format!("{name}s")) {
        return decoding();
    }
    let mut items = Vec::new();
    for element in array_value(payload, &format!("{name}s"))? {
        let row = object_value(element)?;
        let target = child_object(row, name)?.ok_or(MdbListError::Decoding)?;
        let parent = if seasons {
            match child_object(row, "show")? {
                Some(show) => Some(show),
                None => child_object(target, "show")?,
            }
        } else {
            Some(target)
        };
        let number = if seasons {
            Some(
                integer(target, &["number", "season"])
                    .filter(|season| *season >= 0)
                    .ok_or(MdbListError::Decoding)?,
            )
        } else {
            None
        };
        items.push(MdbListDroppedRecord {
            ids: decode_ids(parent.ok_or(MdbListError::Decoding)?)?,
            season: number,
        });
    }
    page(payload, items)
}

/// `decodeMdbListJournal`.
pub fn decode_journal(body: &str) -> Result<MdbListPage<MdbListJournalRecord>, MdbListError> {
    let element = response_element(body)?;
    let payload = object_value(&element)?;
    if flag(payload, "requires_full_sync") == Some(true) {
        return Ok(MdbListPage {
            server_time: timestamp(payload, &["server_time"])?,
            requires_full_sync: true,
            ..MdbListPage::of(Vec::new())
        });
    }
    if matches!(payload.get("journal"), None | Some(Value::Null)) {
        return decoding();
    }
    let mut records = Vec::new();
    for element in array_value(payload, "journal")? {
        let row = object_value(element)?;
        match text(row, &["category"]).as_deref() {
            Some("rated") => continue,
            Some("watched") => {}
            _ => return decoding(),
        }
        let item_type = text(row, &["item_type"]);
        let kind = MdbListItemType::ENTRIES
            .into_iter()
            .find(|kind| {
                item_type
                    .as_deref()
                    .is_some_and(|value| value.eq_ignore_ascii_case(kind.name()))
            })
            .ok_or(MdbListError::Decoding)?;
        let season = integer(row, &["season"]);
        let episode = integer(row, &["episode"]);
        if !episode_coordinates_valid(kind, season, episode) {
            return decoding();
        }
        let removed = match text(row, &["status"]).as_deref() {
            Some("added") => false,
            Some("removed") => true,
            _ => return decoding(),
        };
        let watched_at = timestamp(row, &["value_at"])?;
        if !removed && watched_at.is_none() {
            return decoding();
        }
        records.push(MdbListJournalRecord {
            kind,
            ids: decode_ids(child_object(row, "ids")?.ok_or(MdbListError::Decoding)?)?,
            removed,
            action_at: timestamp(row, &["action_at"])?.ok_or(MdbListError::Decoding)?,
            watched_at,
            season,
            episode,
            episode_tmdb_id: number(row, &["episode_tmdb_id"]),
            episode_tvdb_id: number(row, &["episode_tvdb_id"]),
        });
    }
    page(payload, records)
}

// ---- `MdbListWatchedDecoder` ----

/// `decodeMdbListWatched`.
pub fn decode_watched(body: &str) -> Result<MdbListPage<MdbListWatchedRecord>, MdbListError> {
    let element = response_element(body)?;
    let payload = object_value(&element)?;
    if !["movies", "shows", "seasons", "episodes"]
        .iter()
        .any(|key| payload.contains_key(*key))
    {
        return decoding();
    }
    let mut records = Vec::new();
    for kind in MdbListItemType::ENTRIES {
        let name = kind.lower();
        for item in array_value(payload, &format!("{name}s"))? {
            let row = object_value(item)?;
            let target = child_object(row, name)?.ok_or(MdbListError::Decoding)?;
            let parent = if matches!(kind, MdbListItemType::Season | MdbListItemType::Episode) {
                match child_object(row, "show")? {
                    Some(show) => show,
                    None => child_object(target, "show")?.ok_or(MdbListError::Decoding)?,
                }
            } else {
                target
            };
            let media = decode_media(parent)?;
            if let Some(record) = watched_record(kind, row, target, &media, None)? {
                records.push(record);
            }
            if kind == MdbListItemType::Show {
                records.extend(nested_episodes(row, &media)?);
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    records.retain(|record| seen.insert(record.key()));
    page(payload, records)
}

fn watched_record(
    kind: MdbListItemType,
    row: &Json,
    target: &Json,
    media: &MdbListMedia,
    season_override: Option<i32>,
) -> Result<Option<MdbListWatchedRecord>, MdbListError> {
    let Some(watched_at) = timestamp(row, &["last_watched_at", "watched_at"])? else {
        return Ok(None);
    };
    let season = match kind {
        MdbListItemType::Season => integer(target, &["number", "season"]),
        MdbListItemType::Episode => season_override.or_else(|| integer(target, &["season"])),
        _ => None,
    };
    let episode = if kind == MdbListItemType::Episode {
        integer(target, &["number", "episode"])
    } else {
        None
    };
    if !episode_coordinates_valid(kind, season, episode) {
        return decoding();
    }
    let ids = child_object(target, "ids")?;
    let is_episode = kind == MdbListItemType::Episode;
    Ok(Some(MdbListWatchedRecord {
        kind,
        media: media.clone(),
        watched_at,
        season,
        episode,
        episode_title: text(target, &["title", "name"]).filter(|_| is_episode),
        episode_tmdb_id: ids
            .and_then(|ids| number(ids, &["tmdb", "tmdbid"]))
            .filter(|_| is_episode),
        episode_tvdb_id: ids
            .and_then(|ids| number(ids, &["tvdb", "tvdbid"]))
            .filter(|_| is_episode),
    }))
}

fn nested_episodes(row: &Json, media: &MdbListMedia) -> Result<Vec<MdbListWatchedRecord>, MdbListError> {
    let mut records = Vec::new();
    for element in array_value(row, "seasons")? {
        let season = object_value(element)?;
        let number = integer(season, &["number", "season"]).ok_or(MdbListError::Decoding)?;
        for episode in array_value(season, "episodes")? {
            let target = object_value(episode)?;
            if let Some(record) =
                watched_record(MdbListItemType::Episode, target, target, media, Some(number))?
            {
                records.push(record);
            }
        }
    }
    Ok(records)
}

// ---- `MdbListUserRatingDecoder` ----

/// `decodeMdbListUserRatings`: malformed rows are skipped.
pub fn decode_user_ratings(body: &str) -> Result<MdbListPage<MdbListRatingRecord>, MdbListError> {
    let element = response_element(body)?;
    let payload = object_value(&element)?;
    if !["movies", "shows", "seasons", "episodes"]
        .iter()
        .any(|key| payload.contains_key(*key))
    {
        return decoding();
    }
    let mut records = Vec::new();
    for kind in MdbListItemType::ENTRIES {
        for element in array_value(payload, &format!("{}s", kind.lower()))? {
            if let Ok(record) = object_value(element).and_then(|row| rating_record(kind, row)) {
                records.push(record);
            }
        }
    }
    page(payload, records)
}

/// `mdbListRatingFailures`.
pub fn rating_failures(body: &str) -> Result<usize, MdbListError> {
    let element = response_element(body)?;
    let payload = object_value(&element)?;
    let not_found: usize = match payload.get("not_found") {
        Some(Value::Object(values)) => values
            .values()
            .map(|value| match value {
                Value::Array(items) => items.len(),
                Value::String(text) => text.parse().unwrap_or(0),
                Value::Number(number) => number.to_string().parse().unwrap_or(0),
                Value::Bool(_) => 0,
                _ => 0,
            })
            .sum(),
        _ => 0,
    };
    let errors = match payload.get("errors") {
        Some(Value::Array(items)) => items.len(),
        _ => 0,
    };
    Ok(not_found + errors)
}

fn rating_record(kind: MdbListItemType, row: &Json) -> Result<MdbListRatingRecord, MdbListError> {
    let target = child_object(row, kind.lower())?.unwrap_or(row);
    let parent = match kind {
        MdbListItemType::Movie | MdbListItemType::Show => target,
        _ => match child_object(row, "show")? {
            Some(show) => show,
            None => child_object(target, "show")?.ok_or(MdbListError::Decoding)?,
        },
    };
    let rating = text(row, &["rating_precise", "rating"])
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| *value > 0.0 && *value <= 10.0)
        .ok_or(MdbListError::Decoding)?;
    let season = match kind {
        MdbListItemType::Season => integer(target, &["number", "season"]),
        MdbListItemType::Episode => integer(target, &["season"]),
        _ => None,
    };
    let episode = if kind == MdbListItemType::Episode {
        integer(target, &["number", "episode"])
    } else {
        None
    };
    if !episode_coordinates_valid(kind, season, episode) {
        return decoding();
    }
    let ids = if kind == MdbListItemType::Episode {
        child_object(target, "ids")?
    } else {
        None
    };
    Ok(MdbListRatingRecord {
        kind,
        media: decode_media(parent)?,
        rating,
        rated_at: timestamp(row, &["rated_at"])?.ok_or(MdbListError::Decoding)?,
        season,
        episode,
        episode_tmdb_id: ids.and_then(|ids| number(ids, &["tmdb", "tmdbid"])),
        episode_tvdb_id: ids.and_then(|ids| number(ids, &["tvdb", "tvdbid"])),
    })
}

// ---- `MdbListMediaIndex` ----

/// `MdbListMediaIndex`: the richest known media per id, movies and shows apart.
pub struct MdbListMediaIndex {
    by_alias: HashMap<(bool, String), MdbListMedia>,
}

impl MdbListMediaIndex {
    pub fn new(snapshot: &MdbListSyncSnapshot) -> Self {
        let mut index = Self {
            by_alias: HashMap::new(),
        };
        for record in &snapshot.watched {
            index.add(record.kind, &record.media);
        }
        for session in &snapshot.playback {
            index.add(session.kind, &session.media);
        }
        index
    }

    pub fn add(&mut self, kind: MdbListItemType, media: &MdbListMedia) -> MdbListMedia {
        let movie = kind == MdbListItemType::Movie;
        let merged = media
            .ids
            .aliases()
            .iter()
            .filter_map(|alias| self.by_alias.get(&(movie, alias.clone())).cloned())
            .fold(media.clone(), |acc, known| acc.merged(&known));
        for alias in merged.ids.aliases() {
            self.by_alias.insert((movie, alias), merged.clone());
        }
        merged
    }

    pub fn resolve(&self, kind: MdbListItemType, ids: &MdbListIds) -> MdbListMedia {
        let movie = kind == MdbListItemType::Movie;
        ids.aliases()
            .iter()
            .find_map(|alias| self.by_alias.get(&(movie, alias.clone())))
            .map(|known| MdbListMedia {
                ids: known.ids.merged(ids),
                ..known.clone()
            })
            .unwrap_or_else(|| MdbListMedia::of(ids.clone()))
    }
}

/// Kotlin `groupBy` + `maxBy` (the first maximum wins), in first-key order.
fn latest_per_key<T>(
    items: Vec<T>,
    key: impl Fn(&T) -> String,
    at: impl Fn(&T) -> Result<i64, MdbListError>,
) -> Result<Vec<T>, MdbListError> {
    let mut groups: IndexMap<String, (i64, T)> = IndexMap::new();
    for item in items {
        let time = at(&item)?;
        let key = key(&item);
        match groups.get_mut(&key) {
            Some((best, current)) => {
                if time > *best {
                    *best = time;
                    *current = item;
                }
            }
            None => {
                groups.insert(key, (time, item));
            }
        }
    }
    Ok(groups.into_values().map(|(_, item)| item).collect())
}

/// `MdbListSyncSnapshot.normalizeMedia`.
pub fn normalize_media(snapshot: MdbListSyncSnapshot) -> Result<MdbListSyncSnapshot, MdbListError> {
    let index = MdbListMediaIndex::new(&snapshot);
    let watched = snapshot
        .watched
        .iter()
        .map(|record| MdbListWatchedRecord {
            media: index.resolve(record.kind, &record.media.ids),
            ..record.clone()
        })
        .collect::<Vec<_>>();
    let playback = snapshot
        .playback
        .iter()
        .map(|session| MdbListPlayback {
            media: index.resolve(session.kind, &session.media.ids),
            ..session.clone()
        })
        .collect::<Vec<_>>();
    Ok(MdbListSyncSnapshot {
        watched: latest_per_key(watched, MdbListWatchedRecord::key, |record| {
            mdblist_timestamp(&record.watched_at)
        })?,
        playback: latest_per_key(
            playback,
            |session| match session.id {
                Some(id) => format!("id:{id}"),
                None => format!(
                    "{}:{}:{}:{}",
                    session.kind.name(),
                    session.media.ids.key(),
                    kotlin_nullable(session.season),
                    kotlin_nullable(session.episode)
                ),
            },
            |session| mdblist_timestamp(&session.updated_at),
        )?,
        ..snapshot
    })
}

fn kotlin_nullable(value: Option<i32>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "null".into())
}

// ---- `MdbListSyncEngine` ----

/// `MdbListSyncRemote`.
pub trait MdbListSyncRemote: Send + Sync {
    fn activities(&self) -> impl Future<Output = Result<MdbListActivities, MdbListError>> + Send;
    fn watched(&self) -> impl Future<Output = Result<Vec<MdbListWatchedRecord>, MdbListError>> + Send;
    fn journal(
        &self,
        since: &str,
    ) -> impl Future<Output = Result<MdbListPage<MdbListJournalRecord>, MdbListError>> + Send;
    fn playback(&self) -> impl Future<Output = Result<Vec<MdbListPlayback>, MdbListError>> + Send;
    fn dropped(&self) -> impl Future<Output = Result<Vec<MdbListDroppedRecord>, MdbListError>> + Send;
    fn ratings(&self) -> impl Future<Output = Result<Vec<MdbListRatingRecord>, MdbListError>> + Send;
}

const JOURNAL_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1_000;

/// `MdbListSyncEngine.synchronize`: every bucket whose activity changed (or was invalidated) is
/// downloaded again; watched history follows the journal when it is recent enough.
pub async fn synchronize<R: MdbListSyncRemote>(
    remote: &R,
    previous: &MdbListSyncSnapshot,
    include_ratings: bool,
    now: &(dyn Fn() -> i64 + Send + Sync),
) -> Result<MdbListSyncSnapshot, MdbListError> {
    let activities = remote.activities().await?;
    let previous_activities = previous.activities.as_ref();
    let full = !previous.is_initialized || previous_activities.is_none();
    let expired = match &previous.watermark {
        None => true,
        Some(watermark) => {
            let age = mdblist_timestamp(&activities.server_time)? - mdblist_timestamp(watermark)?;
            !(0..JOURNAL_RETENTION_MS).contains(&age)
        }
    };
    let invalidated = |bucket| previous.invalidated_buckets.contains(&bucket);
    let changed = |check: fn(&MdbListActivities, &MdbListActivities) -> bool| {
        previous_activities.is_some_and(|previous| check(&activities, previous))
    };
    let (watched, watched_reused) = if full || expired || invalidated(MdbListSyncBucket::Watched) {
        (remote.watched().await?, false)
    } else if changed(MdbListActivities::watched_changed) {
        let journal = remote
            .journal(previous.watermark.as_deref().unwrap_or_default())
            .await?;
        if journal.requires_full_sync {
            (remote.watched().await?, false)
        } else {
            (apply_journal(previous, &journal.items)?, false)
        }
    } else {
        (previous.watched.clone(), true)
    };
    let (playback, playback_reused) = if full
        || expired
        || invalidated(MdbListSyncBucket::Playback)
        || changed(MdbListActivities::playback_changed)
    {
        (remote.playback().await?, false)
    } else {
        (previous.playback.clone(), true)
    };
    let dropped = if full
        || expired
        || invalidated(MdbListSyncBucket::Dropped)
        || changed(MdbListActivities::dropped_changed)
    {
        remote.dropped().await?
    } else {
        previous.dropped.clone()
    };
    let ratings = if !include_ratings {
        None
    } else if previous.ratings.is_none()
        || full
        || expired
        || invalidated(MdbListSyncBucket::Ratings)
        || changed(MdbListActivities::ratings_changed)
    {
        match remote.ratings().await {
            Ok(ratings) => Some(ratings),
            Err(MdbListError::Cancelled) => return Err(MdbListError::Cancelled),
            Err(_) => previous.ratings.clone(),
        }
    } else {
        previous.ratings.clone()
    };
    let next = MdbListSyncSnapshot {
        watched,
        playback,
        dropped,
        ratings,
        watermark: Some(activities.server_time.clone()),
        activities: Some(activities),
        checked_at_epoch_ms: Some(now()),
        is_initialized: true,
        invalidated_buckets: BTreeSet::new(),
        ..previous.clone()
    };
    if watched_reused && playback_reused {
        Ok(next)
    } else {
        normalize_media(next)
    }
}

/// `applyMdbListJournal`.
pub fn apply_journal(
    snapshot: &MdbListSyncSnapshot,
    journal: &[MdbListJournalRecord],
) -> Result<Vec<MdbListWatchedRecord>, MdbListError> {
    let mut index = MdbListMediaIndex::new(snapshot);
    for change in journal {
        index.add(change.kind, &MdbListMedia::of(change.ids.clone()));
    }
    let mut records: IndexMap<String, MdbListWatchedRecord> = IndexMap::new();
    for record in &snapshot.watched {
        let key = MdbListWatchedRecord {
            media: index.resolve(record.kind, &record.media.ids),
            ..record.clone()
        }
        .key();
        records.insert(key, record.clone());
    }
    let mut ordered = journal
        .iter()
        .map(|change| Ok((mdblist_timestamp(&change.action_at)?, change)))
        .collect::<Result<Vec<_>, MdbListError>>()?;
    ordered.sort_by_key(|(at, _)| *at);
    for (_, change) in ordered {
        let record = MdbListWatchedRecord {
            kind: change.kind,
            media: index.resolve(change.kind, &change.ids),
            watched_at: change
                .watched_at
                .clone()
                .unwrap_or_else(|| change.action_at.clone()),
            season: change.season,
            episode: change.episode,
            episode_title: None,
            episode_tmdb_id: change.episode_tmdb_id,
            episode_tvdb_id: change.episode_tvdb_id,
        };
        let key = record.key();
        if change.removed {
            records.shift_remove(&key);
        } else {
            let previous = records.get(&key);
            let next = MdbListWatchedRecord {
                episode_title: previous.and_then(|previous| previous.episode_title.clone()),
                episode_tmdb_id: record
                    .episode_tmdb_id
                    .or_else(|| previous.and_then(|previous| previous.episode_tmdb_id)),
                episode_tvdb_id: record
                    .episode_tvdb_id
                    .or_else(|| previous.and_then(|previous| previous.episode_tvdb_id)),
                ..record
            };
            records.insert(key, next);
        }
    }
    Ok(records.into_values().collect())
}

// ---- `MdbListHttpSyncRemote` ----

/// `MdbListHttpSyncRemote`.
pub struct MdbListHttpSyncRemote<'a, E> {
    api: &'a MdbListApiClient<E>,
    scope: MdbListAuthScope,
}

impl<'a, E: MdbListHttpEngine> MdbListHttpSyncRemote<'a, E> {
    pub fn new(api: &'a MdbListApiClient<E>, scope: MdbListAuthScope) -> Self {
        Self { api, scope }
    }

    /// `pages`: cursor or offset pagination of 1000-item pages; a repeated page or more than
    /// 1000 pages is an incomplete response.
    async fn pages<T>(
        &self,
        path: &str,
        initial_query: IndexMap<String, String>,
        decode: impl Fn(&str) -> Result<MdbListPage<T>, MdbListError>,
    ) -> Result<MdbListPage<T>, MdbListError> {
        let mut results = Vec::new();
        let mut visited: Vec<IndexMap<String, String>> = Vec::new();
        let mut query = initial_query.clone();
        query.insert("limit".into(), "1000".into());
        let mut server_time = None;
        let accepted: &[u16] = if path == "/sync/journal" { &[409] } else { &[] };
        for _ in 0..1_000 {
            if visited.contains(&query) {
                return decoding();
            }
            visited.push(query.clone());
            let response = self.api.get(path, query.clone(), self.scope, accepted).await?;
            let page = decode(&response.body)?;
            if page.requires_full_sync {
                return Ok(MdbListPage {
                    items: Vec::new(),
                    ..page
                });
            }
            if response.status == 409 {
                return Err(MdbListError::api(Some(response.status), response.error_code()));
            }
            server_time = server_time.or(page.server_time);
            results.extend(page.items);
            query = if let Some(cursor) = page.next_cursor {
                let mut next = initial_query.clone();
                next.shift_remove("since");
                next.insert("limit".into(), "1000".into());
                next.insert("cursor".into(), cursor);
                next
            } else if let Some(offset) = page.next_offset {
                if path == "/sync/journal" {
                    return decoding();
                }
                let mut next = initial_query.clone();
                next.insert("limit".into(), "1000".into());
                next.insert("offset".into(), offset.to_string());
                next
            } else {
                return Ok(MdbListPage {
                    server_time,
                    ..MdbListPage::of(results)
                });
            };
        }
        decoding()
    }
}

impl<E: MdbListHttpEngine> MdbListSyncRemote for MdbListHttpSyncRemote<'_, E> {
    async fn activities(&self) -> Result<MdbListActivities, MdbListError> {
        let response = self
            .api
            .get("/sync/last_activities", IndexMap::new(), self.scope, &[])
            .await?;
        decode_activities(&response.body)
    }

    async fn watched(&self) -> Result<Vec<MdbListWatchedRecord>, MdbListError> {
        let query = IndexMap::from([("append_to_response".to_string(), "poster".to_string())]);
        Ok(self.pages("/sync/watched", query, decode_watched).await?.items)
    }

    async fn journal(&self, since: &str) -> Result<MdbListPage<MdbListJournalRecord>, MdbListError> {
        let query = IndexMap::from([("since".to_string(), since.to_string())]);
        self.pages("/sync/journal", query, decode_journal).await
    }

    async fn playback(&self) -> Result<Vec<MdbListPlayback>, MdbListError> {
        let response = self
            .api
            .get("/sync/playback", IndexMap::new(), self.scope, &[])
            .await?;
        decode_playback(&response.body)
    }

    async fn dropped(&self) -> Result<Vec<MdbListDroppedRecord>, MdbListError> {
        let mut shows = self
            .pages("/sync/dropped", IndexMap::new(), |body| {
                decode_dropped(body, false)
            })
            .await?
            .items;
        let seasons = self
            .pages("/sync/seasons/dropped", IndexMap::new(), |body| {
                decode_dropped(body, true)
            })
            .await?
            .items;
        shows.extend(seasons);
        Ok(shows)
    }

    async fn ratings(&self) -> Result<Vec<MdbListRatingRecord>, MdbListError> {
        Ok(self
            .pages("/sync/ratings", IndexMap::new(), decode_user_ratings)
            .await?
            .items)
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::Mutex;

    pub const TEST_TIME: &str = "2026-09-06T00:00:00Z";

    pub fn movie(id: i64) -> MdbListWatchedRecord {
        MdbListWatchedRecord {
            kind: MdbListItemType::Movie,
            media: MdbListMedia {
                ids: MdbListIds {
                    imdb: Some(format!("tt{id}")),
                    tmdb: Some(id),
                    ..MdbListIds::default()
                },
                title: Some(format!("Movie {id}")),
                ..MdbListMedia::default()
            },
            watched_at: TEST_TIME.into(),
            season: None,
            episode: None,
            episode_title: None,
            episode_tmdb_id: None,
            episode_tvdb_id: None,
        }
    }

    pub fn episode(season: i32, episode: i32, watched_at: &str) -> MdbListWatchedRecord {
        MdbListWatchedRecord {
            kind: MdbListItemType::Episode,
            season: Some(season),
            episode: Some(episode),
            watched_at: watched_at.into(),
            ..movie(1)
        }
    }

    pub fn playback(progress: f32, timestamp: &str) -> MdbListPlayback {
        MdbListPlayback {
            id: Some(7),
            kind: MdbListItemType::Movie,
            media: movie(1).media,
            progress,
            updated_at: timestamp.into(),
            season: None,
            episode: None,
            episode_title: None,
            episode_tmdb_id: None,
            episode_tvdb_id: None,
            runtime_minutes: None,
        }
    }

    pub struct TestRemote {
        pub calls: Mutex<Vec<&'static str>>,
        pub activities: Mutex<MdbListActivities>,
        pub watched: Mutex<Vec<MdbListWatchedRecord>>,
        pub playback: Mutex<Vec<MdbListPlayback>>,
        pub error: Mutex<Option<MdbListError>>,
    }

    impl Default for TestRemote {
        fn default() -> Self {
            Self {
                calls: Mutex::default(),
                activities: Mutex::new(MdbListActivities {
                    values: IndexMap::from([("journal_at".to_string(), None)]),
                    server_time: TEST_TIME.into(),
                }),
                watched: Mutex::default(),
                playback: Mutex::default(),
                error: Mutex::default(),
            }
        }
    }

    impl TestRemote {
        pub fn calls(&self) -> Vec<&'static str> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl MdbListSyncRemote for TestRemote {
        async fn activities(&self) -> Result<MdbListActivities, MdbListError> {
            self.calls.lock().unwrap().push("activities");
            if let Some(error) = self.error.lock().unwrap().clone() {
                return Err(error);
            }
            Ok(self.activities.lock().unwrap().clone())
        }

        async fn watched(&self) -> Result<Vec<MdbListWatchedRecord>, MdbListError> {
            self.calls.lock().unwrap().push("watched");
            Ok(self.watched.lock().unwrap().clone())
        }

        async fn journal(&self, _since: &str) -> Result<MdbListPage<MdbListJournalRecord>, MdbListError> {
            self.calls.lock().unwrap().push("journal");
            Ok(MdbListPage::of(Vec::new()))
        }

        async fn playback(&self) -> Result<Vec<MdbListPlayback>, MdbListError> {
            self.calls.lock().unwrap().push("playback");
            Ok(self.playback.lock().unwrap().clone())
        }

        async fn dropped(&self) -> Result<Vec<MdbListDroppedRecord>, MdbListError> {
            self.calls.lock().unwrap().push("dropped");
            Ok(Vec::new())
        }

        async fn ratings(&self) -> Result<Vec<MdbListRatingRecord>, MdbListError> {
            self.calls.lock().unwrap().push("ratings");
            Ok(Vec::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    fn fails(result: Result<impl std::fmt::Debug, MdbListError>) {
        assert_eq!(result.unwrap_err(), MdbListError::Decoding);
    }

    #[test]
    fn watched_episodes_preserve_show_identity_and_separate_episode_ids() {
        let result = decode_watched(
            r#"{
          "episodes":[{"last_watched_at":"2026-09-01T12:00:00Z","episode":{
            "season":2,"number":3,"name":"Third","ids":{"tmdb":500,"tvdb":600},
            "show":{"title":"Series","ids":{"imdb":"tt1234","tmdb":50,"mdblist":"abc"}}
          }}],"pagination":{"next_cursor":"opaque+/="}
        }"#,
        )
        .unwrap();

        let episode = &result.items[0];
        assert_eq!(result.items.len(), 1);
        assert_eq!(episode.media.ids.tmdb, Some(50));
        assert_eq!(episode.media.ids.content_id(), "tt1234");
        assert_eq!(episode.episode_tmdb_id, Some(500));
        assert_eq!(episode.episode_tvdb_id, Some(600));
        assert_eq!(episode.season, Some(2));
        assert_eq!(episode.episode, Some(3));
        assert_eq!(result.next_cursor.as_deref(), Some("opaque+/="));
    }

    #[test]
    fn all_watched_types_and_explicit_nested_episodes_decode_without_inventing_history() {
        let result = decode_watched(
            r#"{
          "movies":[{"watched_at":"2026-09-01T12:00:00+00:00","movie":{"ids":{"tmdb":1}}}],
          "shows":[{"watched_at":"2026-09-01T12:00:00Z","show":{"ids":{"tmdb":2},"total_aired_episodes":100},
            "seasons":[{"number":1,"episodes":[{"number":4,"watched_at":"2026-09-01T12:00:00Z"},{"number":5}]}]}],
          "seasons":[{"watched_at":"2026-09-01T12:00:00Z","season":{"number":2,"ids":{"tmdb":200},"show":{"ids":{"tmdb":2}}}}]
        }"#,
        )
        .unwrap();

        assert_eq!(result.items.len(), 4);
        assert_eq!(
            result
                .items
                .iter()
                .filter(|record| record.kind == MdbListItemType::Episode)
                .map(|record| record.episode)
                .collect::<Vec<_>>(),
            vec![Some(4)]
        );
        assert_eq!(
            result
                .items
                .iter()
                .find(|record| record.kind == MdbListItemType::Season)
                .unwrap()
                .media
                .ids
                .tmdb,
            Some(2)
        );
    }

    #[test]
    fn incomplete_identity_coordinates_or_dates_fail_instead_of_publishing_partial_history() {
        for body in [
            "{}",
            "[]",
            "{broken}",
            r#"{"movies":[{"watched_at":"today","movie":{"ids":{"tmdb":1}}}]}"#,
            r#"{"movies":[{"watched_at":"2026-09-01T12:00:00Z","movie":{"ids":{"tmdb":0}}}]}"#,
            r#"{"episodes":[{"watched_at":"2026-09-01T12:00:00Z","episode":{"number":1,"ids":{"tmdb":500},"show":{"ids":{"tmdb":5}}}}]}"#,
        ] {
            fails(decode_watched(body));
        }
    }

    #[test]
    fn paused_episodes_accept_legacy_identifier_names_and_unknown_runtime() {
        let result = decode_playback(
            r#"[{
          "id":7,"type":"episode","progress":42.25,"runtime":0,"updated_at":"2026-09-01T12:00:00Z",
          "show":{"title":"Series","ids":{"imdbid":"tt1234","tmdbid":50}},
          "episode":{"season":0,"number":1,"title":"Special","ids":{"tmdbid":500}}
        }]"#,
        )
        .unwrap();
        let result = &result[0];

        assert_eq!(result.progress, 42.25);
        assert_eq!(result.media.ids.tmdb, Some(50));
        assert_eq!(result.episode_tmdb_id, Some(500));
        assert_eq!(result.season, Some(0));
        assert_eq!(result.runtime_minutes, None);
    }

    #[test]
    fn invalid_playback_percentages_and_missing_coordinates_are_rejected() {
        for progress in ["NaN", "Infinity", "-1", "101"] {
            fails(decode_playback(&format!(
                r#"[{{"id":1,"type":"movie","progress":"{progress}","paused_at":"2026-09-01T12:00:00Z","movie":{{"ids":{{"tmdb":1}}}}}}]"#
            )));
        }
        fails(decode_playback(
            r#"[{"id":1,"type":"episode","progress":10,"paused_at":"2026-09-01T12:00:00Z","show":{"ids":{"tmdb":1}},"episode":{"number":1}}]"#,
        ));
    }

    #[test]
    fn dropped_seasons_use_parent_identifiers_and_retain_season_zero() {
        let show = decode_dropped(r#"{"shows":[{"show":{"ids":{"tmdb":5}}}]}"#, false)
            .unwrap()
            .items
            .remove(0);
        let season = decode_dropped(
            r#"{"seasons":[{"season":{"number":0,"ids":{"tmdb":500},"show":{"ids":{"tmdb":5}}}}]}"#,
            true,
        )
        .unwrap()
        .items
        .remove(0);
        assert_eq!(show.ids.tmdb, Some(5));
        assert_eq!(show.season, None);
        assert_eq!(season.ids.tmdb, Some(5));
        assert_eq!(season.season, Some(0));
    }

    #[test]
    fn journal_separates_server_action_from_backdated_watch_time_and_ignores_ratings() {
        let result = decode_journal(
            r#"{"journal":[
          {"category":"rated"},
          {"category":"watched","item_type":"episode","ids":{"mdblist":"abc","tmdb":5},"status":"added","action_at":"2026-09-01T12:00:00Z","value_at":"2020-01-01T00:00:00Z","season":1,"episode":3,"episode_tmdb_id":500},
          {"category":"watched","item_type":"movie","ids":{"tmdb":6},"status":"removed","action_at":"2026-09-01T12:00:01Z","value_at":null}
        ],"server_time":"2026-09-01T12:00:02Z","pagination":{"has_more":false}}"#,
        )
        .unwrap();

        assert_eq!(result.items.len(), 2);
        assert_eq!(
            result.items[0].watched_at.as_deref(),
            Some("2020-01-01T00:00:00Z")
        );
        assert_eq!(result.items[0].ids.tmdb, Some(5));
        assert_eq!(result.items[0].episode_tmdb_id, Some(500));
        assert!(result.items[1].removed);
    }

    #[test]
    fn empty_filtered_journal_page_still_preserves_its_continuation() {
        let page = decode_journal(
            r#"{"journal":[{"category":"rated"}],"pagination":{"has_more":true,"next_cursor":"next"}}"#,
        )
        .unwrap();
        assert!(page.items.is_empty());
        assert_eq!(page.next_cursor.as_deref(), Some("next"));
    }

    #[test]
    fn expired_journals_request_full_sync_and_malformed_journals_fail() {
        assert!(
            decode_journal(r#"{"requires_full_sync":true,"reason":"sync_window_expired"}"#)
                .unwrap()
                .requires_full_sync
        );
        for body in [
            "{}",
            r#"{"journal":null}"#,
            r#"{"journal":[],"pagination":{"has_more":true}}"#,
        ] {
            fails(decode_journal(body));
        }
    }

    #[test]
    fn activity_comparison_includes_removals_and_tolerates_unrelated_metadata() {
        let previous = decode_activities(
            r#"{"server_time":"2026-09-01T12:00:00Z","watched_at":null,"journal_at":null,"paused_at":null,"dropped_at":null,"version":2}"#,
        )
        .unwrap();
        let next = decode_activities(
            r#"{"server_time":"2026-09-01T12:00:10Z","watched_at":null,"journal_at":"2026-09-01T12:00:05Z","paused_at":null,"dropped_at":null,"version":3}"#,
        )
        .unwrap();
        assert!(next.watched_changed(&previous));
        assert!(!next.playback_changed(&previous));
        assert!(!next.dropped_changed(&previous));
        assert!(!next.values.contains_key("version"));
    }

    #[test]
    fn legacy_pagination_continues_by_total_and_cursor_pagination_takes_priority() {
        let offset =
            decode_watched(r#"{"movies":[],"pagination":{"total":3000,"offset":0,"limit":1000}}"#).unwrap();
        let cursor = decode_watched(
            r#"{"movies":[],"pagination":{"total":3000,"offset":0,"limit":1000,"next_cursor":"next"}}"#,
        )
        .unwrap();
        assert_eq!(offset.next_offset, Some(1000));
        assert_eq!(cursor.next_offset, None);
        assert_eq!(cursor.next_cursor.as_deref(), Some("next"));
    }

    #[test]
    fn local_timestamps_are_read_as_utc() {
        assert_eq!(
            mdblist_timestamp("2026-09-01 12:00:00").unwrap(),
            mdblist_timestamp("2026-09-01T12:00:00Z").unwrap()
        );
        assert_eq!(
            mdblist_timestamp("2026-09-01 12:00:00.5").unwrap(),
            mdblist_timestamp("2026-09-01T12:00:00.500Z").unwrap()
        );
        assert!(mdblist_timestamp("today").is_err());
        assert_eq!(instant_string(mdblist_timestamp(TEST_TIME).unwrap()), TEST_TIME);
    }

    fn initialized(remote: &TestRemote) -> MdbListSyncSnapshot {
        MdbListSyncSnapshot {
            watched: vec![movie(1)],
            activities: Some(remote.activities.lock().unwrap().clone()),
            watermark: Some(TEST_TIME.into()),
            checked_at_epoch_ms: Some(0),
            is_initialized: true,
            ..MdbListSyncSnapshot::new(42)
        }
    }

    #[tokio::test]
    async fn first_sync_downloads_every_bucket() {
        let remote = TestRemote::default();
        *remote.watched.lock().unwrap() = vec![movie(1)];

        let next = synchronize(&remote, &MdbListSyncSnapshot::new(42), false, &|| 5)
            .await
            .unwrap();

        assert_eq!(
            remote.calls(),
            vec!["activities", "watched", "playback", "dropped"]
        );
        assert!(next.is_initialized);
        assert_eq!(next.watermark.as_deref(), Some(TEST_TIME));
        assert_eq!(next.checked_at_epoch_ms, Some(5));
        assert_eq!(next.watched.len(), 1);
    }

    #[tokio::test]
    async fn unchanged_activities_reuse_every_bucket() {
        let remote = TestRemote::default();
        let previous = initialized(&remote);

        let next = synchronize(&remote, &previous, false, &|| 5).await.unwrap();

        assert_eq!(remote.calls(), vec!["activities"]);
        assert_eq!(next.watched, previous.watched);
    }

    #[tokio::test]
    async fn changed_watch_activity_reads_the_journal_and_invalidated_buckets_reload() {
        let remote = TestRemote::default();
        let mut previous = initialized(&remote);
        remote
            .activities
            .lock()
            .unwrap()
            .values
            .insert("journal_at".into(), Some("2026-09-05T00:00:00Z".into()));
        synchronize(&remote, &previous, false, &|| 5).await.unwrap();
        assert_eq!(remote.calls(), vec!["activities", "journal"]);

        remote.calls.lock().unwrap().clear();
        previous.invalidated_buckets.insert(MdbListSyncBucket::Playback);
        let next = synchronize(&remote, &previous, false, &|| 5).await.unwrap();
        assert!(remote.calls().contains(&"playback"));
        assert!(next.invalidated_buckets.is_empty());
    }

    #[tokio::test]
    async fn ratings_are_read_only_when_requested() {
        let remote = TestRemote::default();
        let previous = initialized(&remote);

        let next = synchronize(&remote, &previous, true, &|| 5).await.unwrap();

        assert_eq!(remote.calls(), vec!["activities", "ratings"]);
        assert_eq!(next.ratings, Some(Vec::new()));
    }

    #[test]
    fn journal_applies_changes_in_action_order_and_keeps_episode_details() {
        let mut snapshot = MdbListSyncSnapshot::new(42);
        let mut known = episode(1, 3, TEST_TIME);
        known.episode_title = Some("Third".into());
        snapshot.watched = vec![movie(2), known];
        let change = |removed: bool, kind: MdbListItemType, action_at: &str| MdbListJournalRecord {
            kind,
            ids: MdbListIds {
                tmdb: Some(if kind == MdbListItemType::Movie { 2 } else { 1 }),
                ..MdbListIds::default()
            },
            removed,
            action_at: action_at.into(),
            watched_at: (!removed).then(|| "2020-01-01T00:00:00Z".to_string()),
            season: (kind == MdbListItemType::Episode).then_some(1),
            episode: (kind == MdbListItemType::Episode).then_some(3),
            episode_tmdb_id: None,
            episode_tvdb_id: None,
        };

        let records = apply_journal(
            &snapshot,
            &[
                change(false, MdbListItemType::Episode, "2026-09-02T00:00:00Z"),
                change(true, MdbListItemType::Movie, "2026-09-01T00:00:00Z"),
            ],
        )
        .unwrap();

        assert_eq!(records.len(), 1);
        assert_eq!(records[0].episode_title.as_deref(), Some("Third"));
        assert_eq!(records[0].watched_at, "2020-01-01T00:00:00Z");
    }

    #[test]
    fn snapshot_round_trips_through_storage_json() {
        let snapshot = MdbListSyncSnapshot {
            watched: vec![movie(1)],
            playback: vec![playback(40.0, TEST_TIME)],
            invalidated_buckets: BTreeSet::from([MdbListSyncBucket::Watched]),
            ..MdbListSyncSnapshot::new(42)
        };
        let json = serde_json::to_string(&snapshot).unwrap();
        assert!(json.contains("\"invalidatedBuckets\":[\"WATCHED\"]"));
        assert!(json.contains("\"type\":\"MOVIE\""));
        assert_eq!(
            serde_json::from_str::<MdbListSyncSnapshot>(&json).unwrap(),
            snapshot
        );
    }
}
