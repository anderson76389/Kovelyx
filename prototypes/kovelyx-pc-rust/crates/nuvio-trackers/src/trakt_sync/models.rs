//! `TraktSyncModels.kt`. The lists are shared (`Arc`), so a snapshot is cheap to copy and
//! "the same list as before" is a pointer comparison, as `===` upstream.

use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// `TraktSyncIds` / `TraktSyncIdsDto`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TraktSyncIds {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trakt: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imdb: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmdb: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tvdb: Option<i64>,
}

pub(crate) fn filled(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|value| !value.trim().is_empty())
}

fn same_text(a: &Option<String>, b: &Option<String>) -> bool {
    match (filled(a), b.as_deref()) {
        (Some(a), Some(b)) => a.to_lowercase() == b.to_lowercase(),
        _ => false,
    }
}

impl TraktSyncIds {
    /// `toSyncIds`: blank texts removed, `None` without any id.
    pub fn cleaned(self) -> Option<Self> {
        let ids = Self {
            slug: filled(&self.slug).map(str::to_owned),
            imdb: filled(&self.imdb).map(str::to_owned),
            ..self
        };
        ids.has_any_id().then_some(ids)
    }

    /// `hasAnyId`.
    pub fn has_any_id(&self) -> bool {
        self.trakt.is_some()
            || filled(&self.slug).is_some()
            || filled(&self.imdb).is_some()
            || self.tmdb.is_some()
            || self.tvdb.is_some()
    }

    /// `matches`: any id but the TVDB one in common.
    pub fn matches(&self, other: &Self) -> bool {
        (self.trakt.is_some() && self.trakt == other.trakt)
            || same_text(&self.imdb, &other.imdb)
            || (self.tmdb.is_some() && self.tmdb == other.tmdb)
            || same_text(&self.slug, &other.slug)
    }
}

/// `TraktExternalIds.toSyncIds`.
impl From<crate::trakt_ids::TraktExternalIds> for TraktSyncIds {
    fn from(ids: crate::trakt_ids::TraktExternalIds) -> Self {
        Self {
            trakt: ids.trakt,
            slug: ids.slug,
            imdb: ids.imdb,
            tmdb: ids.tmdb,
            tvdb: None,
        }
    }
}

/// `TraktSyncActivities`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TraktSyncActivities {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub all: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movies_watched_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movies_paused_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episodes_watched_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episodes_paused_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shows_hidden_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shows_dropped_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watchlist_updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lists_updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movies_rated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shows_rated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episodes_rated_at: Option<String>,
}

impl TraktSyncActivities {
    /// The marker `TraktLibraryRepository` watches: a change of it reloads the library.
    pub fn library_marker(&self) -> String {
        let text = |value: &Option<String>| value.clone().unwrap_or_else(|| "null".to_owned());
        format!(
            "{}|{}",
            text(&self.watchlist_updated_at),
            text(&self.lists_updated_at)
        )
    }
}

/// `TraktSyncMedia`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TraktSyncMedia {
    pub ids: TraktSyncIds,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_minutes: Option<i32>,
}

/// `TraktSyncMovie`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TraktSyncMovie {
    pub media: TraktSyncMedia,
    pub plays: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_watched_at_ms: Option<i64>,
}

/// `TraktSyncEpisode`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TraktSyncEpisode {
    pub season: i32,
    pub number: i32,
    pub plays: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_watched_at_ms: Option<i64>,
}

/// `TraktSyncShow`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TraktSyncShow {
    pub media: TraktSyncMedia,
    pub plays: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_watched_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_at_ms: Option<i64>,
    pub episodes: Vec<TraktSyncEpisode>,
}

impl TraktSyncShow {
    /// Watched, and not before the show's last reset (a Trakt rewatch).
    pub fn counts_since_reset(&self, episode: &TraktSyncEpisode) -> bool {
        episode.plays > 0
            && self
                .reset_at_ms
                .is_none_or(|reset| episode.last_watched_at_ms.unwrap_or(0) > reset)
    }

    /// `countedEpisodes`: without the specials.
    pub fn counted_episodes(&self) -> impl Iterator<Item = &TraktSyncEpisode> {
        self.episodes
            .iter()
            .filter(|episode| episode.season > 0 && episode.number > 0 && self.counts_since_reset(episode))
    }
}

/// `TraktSyncPlaybackEpisode`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TraktSyncPlaybackEpisode {
    pub season: i32,
    pub number: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trakt_id: Option<i64>,
}

/// `TraktSyncPlayback`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TraktSyncPlayback {
    pub id: i64,
    pub progress: f32,
    pub paused_at_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movie: Option<TraktSyncMedia>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show: Option<TraktSyncMedia>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode: Option<TraktSyncPlaybackEpisode>,
}

/// `TraktRatingType`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TraktRatingType {
    #[default]
    Movie,
    Show,
    Episode,
}

/// `TraktSyncRating`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TraktSyncRating {
    #[serde(rename = "type")]
    pub kind: TraktRatingType,
    pub media: TraktSyncMedia,
    pub rating: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rated_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub season: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<i32>,
}

impl TraktSyncRating {
    /// `matches`.
    pub fn matches(
        &self,
        kind: TraktRatingType,
        ids: &TraktSyncIds,
        season: Option<i32>,
        number: Option<i32>,
    ) -> bool {
        self.kind == kind
            && self.media.ids.matches(ids)
            && (kind != TraktRatingType::Episode || (self.season == season && self.number == number))
    }
}

/// `TRAKT_SNAPSHOT_SCHEMA_VERSION`.
pub const TRAKT_SNAPSHOT_SCHEMA_VERSION: i32 = 1;

/// A list of the snapshot, shared between its copies.
#[derive(Debug)]
pub struct Shared<T>(Arc<Vec<T>>);

impl<T> Shared<T> {
    /// `===`: the very same list, not an equal one.
    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> Default for Shared<T> {
    fn default() -> Self {
        Self(Arc::new(Vec::new()))
    }
}

impl<T> From<Vec<T>> for Shared<T> {
    fn from(items: Vec<T>) -> Self {
        Self(Arc::new(items))
    }
}

impl<T> std::ops::Deref for Shared<T> {
    type Target = Vec<T>;

    fn deref(&self) -> &Vec<T> {
        &self.0
    }
}

impl<T: PartialEq> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        self.is_same(other) || self.0 == other.0
    }
}

impl<T: Serialize> Serialize for Shared<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.as_slice().serialize(serializer)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Shared<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Vec::deserialize(deserializer).map(Self::from)
    }
}

/// `TraktSyncSnapshot`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TraktSyncSnapshot {
    pub schema_version: i32,
    pub is_initialized: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activities: Option<TraktSyncActivities>,
    pub watched_movies: Shared<TraktSyncMovie>,
    pub watched_shows: Shared<TraktSyncShow>,
    pub playback: Shared<TraktSyncPlayback>,
    pub dropped_shows: Shared<TraktSyncMedia>,
    /// `None` in a snapshot stored before the ratings were read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ratings: Option<Shared<TraktSyncRating>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_synced_at_epoch_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_checked_at_epoch_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storage_revision: Option<String>,
}

impl TraktSyncSnapshot {
    /// `hasSameListsAs`: only the playback, the activities or the times differ.
    pub fn has_same_lists_as(&self, previous: &Self) -> bool {
        let same_ratings = match (&self.ratings, &previous.ratings) {
            (Some(current), Some(before)) => current.is_same(before),
            (None, None) => true,
            _ => false,
        };
        previous.is_initialized
            && self.is_initialized
            && self.schema_version == previous.schema_version
            && self.watched_movies.is_same(&previous.watched_movies)
            && self.watched_shows.is_same(&previous.watched_shows)
            && self.dropped_shows.is_same(&previous.dropped_shows)
            && same_ratings
    }
}

/// `TraktStoredPlayback`: what changes on every pause, stored apart from the lists.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TraktStoredPlayback {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storage_revision: Option<String>,
    pub playback: Shared<TraktSyncPlayback>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activities: Option<TraktSyncActivities>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_synced_at_epoch_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_checked_at_epoch_ms: Option<i64>,
}

/// `TraktSyncState`.
#[derive(Debug, Clone, Default)]
pub struct TraktSyncState {
    pub snapshot: TraktSyncSnapshot,
    pub is_loading: bool,
    pub has_loaded: bool,
    pub error_message: Option<String>,
    pub failed_at_epoch_ms: Option<i64>,
}
