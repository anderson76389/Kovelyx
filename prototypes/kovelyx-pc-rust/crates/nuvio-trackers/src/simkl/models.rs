//! `SimklSyncModels.kt` and `SimklAnimeIdPreference.kt` at `upstream/Dev` @ `3bc13a527`: the
//! Simkl sync payloads and the stored snapshot (`encodeDefaults`, nulls left out).

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::rewatch::RewatchRunPosition;
pub use crate::tracking::SimklAnimeIdPreference;

/// `SimklMediaType`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SimklMediaType {
    #[default]
    Shows,
    Movies,
    Anime,
}

impl SimklMediaType {
    pub const ALL: [SimklMediaType; 3] = [Self::Shows, Self::Movies, Self::Anime];

    pub fn api_value(self) -> &'static str {
        match self {
            Self::Shows => "shows",
            Self::Movies => "movies",
            Self::Anime => "anime",
        }
    }
}

/// `SimklListStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SimklListStatus {
    #[serde(rename = "watching")]
    Watching,
    #[serde(rename = "plantowatch")]
    PlanToWatch,
    #[serde(rename = "hold")]
    OnHold,
    #[serde(rename = "completed")]
    Completed,
    #[serde(rename = "dropped")]
    Dropped,
}

impl SimklListStatus {
    pub fn api_value(self) -> &'static str {
        match self {
            Self::Watching => "watching",
            Self::PlanToWatch => "plantowatch",
            Self::OnHold => "hold",
            Self::Completed => "completed",
            Self::Dropped => "dropped",
        }
    }
}

/// `SimklListStatus?.hidesContinueWatching`.
pub fn hides_continue_watching(status: Option<SimklListStatus>) -> bool {
    matches!(status, Some(SimklListStatus::OnHold | SimklListStatus::Dropped))
}

/// `SimklMedia`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimklMedia {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poster: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime: Option<i32>,
    pub ids: IndexMap<String, Value>,
}

/// `JsonElement.jsonPrimitive.content`: a primitive's text (`null` for a JSON null).
fn primitive_content(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Null => Some("null".into()),
        Value::Array(_) | Value::Object(_) => None,
    }
}

impl SimklMedia {
    /// `idValue`.
    pub fn id_value(&self, key: &str) -> Option<String> {
        self.ids
            .get(key)
            .and_then(primitive_content)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    }

    /// `simklIdValue`.
    pub fn simkl_id_value(&self) -> Option<String> {
        self.id_value("simkl").or_else(|| self.id_value("simkl_id"))
    }

    /// `stableMediaId`.
    pub fn stable_media_id(&self) -> Option<String> {
        if let Some(id) = self.simkl_id_value() {
            return Some(format!("simkl:{id}"));
        }
        ["imdb", "tmdb", "tvdb", "mal", "anidb", "anilist", "kitsu"]
            .iter()
            .find_map(|key| self.id_value(key).map(|value| format!("{key}:{value}")))
    }
}

/// `SimklEpisodeMapping`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimklEpisodeMapping {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub season: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode: Option<i32>,
}

/// `SimklEpisodeIds`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimklEpisodeIds {
    #[serde(rename = "tvdb_id", skip_serializing_if = "Option::is_none")]
    pub tvdb_id: Option<i64>,
}

/// `SimklEpisode`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimklEpisode {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<i32>,
    #[serde(rename = "watched_at", skip_serializing_if = "Option::is_none")]
    pub watched_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tvdb: Option<SimklEpisodeMapping>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ids: Option<SimklEpisodeIds>,
}

/// `SimklSeason`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimklSeason {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<i32>,
    pub episodes: Vec<SimklEpisode>,
}

/// `SimklLibraryEntry`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimklLibraryEntry {
    #[serde(rename = "mediaType")]
    pub media_type: SimklMediaType,
    #[serde(rename = "localPosterUrl", skip_serializing_if = "Option::is_none")]
    pub local_poster_url: Option<String>,
    #[serde(rename = "added_to_watchlist_at", skip_serializing_if = "Option::is_none")]
    pub added_to_watchlist_at: Option<String>,
    #[serde(rename = "last_watched_at", skip_serializing_if = "Option::is_none")]
    pub last_watched_at: Option<String>,
    #[serde(rename = "user_rated_at", skip_serializing_if = "Option::is_none")]
    pub user_rated_at: Option<String>,
    #[serde(rename = "user_rating", skip_serializing_if = "Option::is_none")]
    pub user_rating: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<SimklListStatus>,
    #[serde(rename = "last_watched", skip_serializing_if = "Option::is_none")]
    pub last_watched: Option<String>,
    #[serde(rename = "next_to_watch", skip_serializing_if = "Option::is_none")]
    pub next_to_watch: Option<String>,
    #[serde(rename = "watched_episodes_count")]
    pub watched_episodes_count: i32,
    #[serde(rename = "total_episodes_count")]
    pub total_episodes_count: i32,
    #[serde(rename = "not_aired_episodes_count")]
    pub not_aired_episodes_count: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show: Option<SimklMedia>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movie: Option<SimklMedia>,
    #[serde(rename = "anime_type", skip_serializing_if = "Option::is_none")]
    pub anime_type: Option<String>,
    pub seasons: Vec<SimklSeason>,
    /// The rewatch sidecar row Simkl returns next to the canonical row when a read asks for
    /// rewatches: it holds the episodes of that viewing, the canonical row never moves.
    #[serde(rename = "is_rewatch", skip_serializing_if = "std::ops::Not::not")]
    pub is_rewatch: bool,
    #[serde(rename = "rewatch_id", skip_serializing_if = "Option::is_none")]
    pub rewatch_id: Option<i64>,
    #[serde(rename = "rewatch_status", skip_serializing_if = "Option::is_none")]
    pub rewatch_status: Option<String>,
}

impl SimklLibraryEntry {
    /// `media`: the movie, else the show.
    pub fn media(&self) -> Option<&SimklMedia> {
        self.movie.as_ref().or(self.show.as_ref())
    }

    /// `stableKey`.
    pub fn stable_key(&self) -> Option<String> {
        self.media()?
            .stable_media_id()
            .map(|id| format!("{}:{id}", self.media_type.api_value()))
    }

    /// `isMovieEntry`: a movie, or an anime movie.
    pub fn is_movie_entry(&self) -> bool {
        self.media_type == SimklMediaType::Movies
            || (self.media_type == SimklMediaType::Anime && self.anime_type.as_deref() == Some("movie"))
    }
}

/// `SimklAllItemsResponse`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SimklAllItemsResponse {
    pub shows: Option<Vec<SimklLibraryEntry>>,
    pub movies: Option<Vec<SimklLibraryEntry>>,
    pub anime: Option<Vec<SimklLibraryEntry>>,
}

impl SimklAllItemsResponse {
    /// `entriesFor`: the entries of a type, tagged with it.
    pub fn entries_for(&self, kind: SimklMediaType) -> Vec<SimklLibraryEntry> {
        let entries = match kind {
            SimklMediaType::Shows => &self.shows,
            SimklMediaType::Movies => &self.movies,
            SimklMediaType::Anime => &self.anime,
        };
        entries
            .iter()
            .flatten()
            .map(|entry| SimklLibraryEntry {
                media_type: kind,
                ..entry.clone()
            })
            .collect()
    }

    /// `presentTypes`.
    pub fn present_types(&self) -> Vec<SimklMediaType> {
        SimklMediaType::ALL
            .into_iter()
            .filter(|kind| match kind {
                SimklMediaType::Shows => self.shows.is_some(),
                SimklMediaType::Movies => self.movies.is_some(),
                SimklMediaType::Anime => self.anime.is_some(),
            })
            .collect()
    }
}

/// `SimklActivitySettings`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimklActivitySettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub all: Option<String>,
}

/// `SimklActivityDomain`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimklActivityDomain {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub all: Option<String>,
    #[serde(rename = "rated_at", skip_serializing_if = "Option::is_none")]
    pub rated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playback: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plantowatch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watching: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hold: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dropped: Option<String>,
    #[serde(rename = "removed_from_list", skip_serializing_if = "Option::is_none")]
    pub removed_from_list: Option<String>,
}

/// `SimklActivities`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimklActivities {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub all: Option<String>,
    pub settings: SimklActivitySettings,
    #[serde(rename = "tv_shows")]
    pub tv_shows: SimklActivityDomain,
    pub movies: SimklActivityDomain,
    pub anime: SimklActivityDomain,
}

impl SimklActivities {
    pub fn domain(&self, kind: SimklMediaType) -> &SimklActivityDomain {
        match kind {
            SimklMediaType::Shows => &self.tv_shows,
            SimklMediaType::Movies => &self.movies,
            SimklMediaType::Anime => &self.anime,
        }
    }
}

/// `SimklPlaybackEpisode`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimklPlaybackEpisode {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub season: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(rename = "tvdb_season", skip_serializing_if = "Option::is_none")]
    pub tvdb_season: Option<i32>,
    #[serde(rename = "tvdb_number", skip_serializing_if = "Option::is_none")]
    pub tvdb_number: Option<i32>,
}

/// `SimklPlaybackSession`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimklPlaybackSession {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub progress: f64,
    #[serde(rename = "paused_at", skip_serializing_if = "Option::is_none")]
    pub paused_at: Option<String>,
    #[serde(rename = "watched_at", skip_serializing_if = "Option::is_none")]
    pub watched_at: Option<String>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode: Option<SimklPlaybackEpisode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show: Option<SimklMedia>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anime: Option<SimklMedia>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movie: Option<SimklMedia>,
}

impl SimklPlaybackSession {
    /// `media`: the movie, the anime, else the show.
    pub fn media(&self) -> Option<&SimklMedia> {
        self.movie.as_ref().or(self.anime.as_ref()).or(self.show.as_ref())
    }

    /// `mediaType`.
    pub fn media_type(&self) -> SimklMediaType {
        if self.movie.is_some() {
            SimklMediaType::Movies
        } else if self.anime.is_some() {
            SimklMediaType::Anime
        } else {
            SimklMediaType::Shows
        }
    }
}

/// `SimklSyncSnapshot`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SimklSyncSnapshot {
    pub is_initialized: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watermark: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activities: Option<SimklActivities>,
    pub entries: Vec<SimklLibraryEntry>,
    pub playback: Vec<SimklPlaybackSession>,
    /// The runs of the account's rewatch sessions. Not part of `entries`: a session shares the show
    /// with its canonical row, whose watch position it must not replace.
    pub rewatch_runs: Vec<RewatchRunPosition>,
    /// The running sessions the runs come from, kept so a change of the mode derives them again.
    pub rewatch_sessions: Vec<SimklLibraryEntry>,
    /// Whether `rewatch_sessions` is the whole set the account holds. While it is not, a sync reads
    /// the sessions in full instead of a delta that would never mention the old ones.
    pub rewatch_sessions_complete: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_synced_at_epoch_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_checked_at_epoch_ms: Option<i64>,
}

/// `SimklSyncUiState`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SimklSyncState {
    pub snapshot: SimklSyncSnapshot,
    pub is_loading: bool,
    pub has_loaded: bool,
    pub error_message: Option<String>,
    pub projection_version: i64,
    /// Bumped on every publication of the repository (the snapshot identity of the upstream).
    pub revision: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_stable_keys() {
        let media: SimklMedia = serde_json::from_str(
            r#"{"title":"Show","ids":{"simkl_id":12,"imdb":"tt1","tmdb":5,"slug":null}}"#,
        )
        .unwrap();
        assert_eq!(media.simkl_id_value().as_deref(), Some("12"));
        assert_eq!(media.id_value("tmdb").as_deref(), Some("5"));
        assert_eq!(media.id_value("slug").as_deref(), Some("null"));
        let entry = SimklLibraryEntry {
            media_type: SimklMediaType::Anime,
            show: Some(media),
            anime_type: Some("movie".into()),
            ..SimklLibraryEntry::default()
        };
        assert_eq!(entry.stable_key().as_deref(), Some("anime:simkl:12"));
        assert!(entry.is_movie_entry());
        let fallback: SimklMedia = serde_json::from_str(r#"{"ids":{"tmdb":"9","imdb":" "}}"#).unwrap();
        assert_eq!(fallback.stable_media_id().as_deref(), Some("tmdb:9"));
    }

    #[test]
    fn snapshot_round_trip_keeps_defaults_and_drops_nulls() {
        let snapshot = SimklSyncSnapshot {
            is_initialized: true,
            watermark: Some("2026-01-01T00:00:00Z".into()),
            entries: vec![SimklLibraryEntry {
                media_type: SimklMediaType::Movies,
                status: Some(SimklListStatus::PlanToWatch),
                movie: Some(SimklMedia::default()),
                ..SimklLibraryEntry::default()
            }],
            ..SimklSyncSnapshot::default()
        };
        let json = serde_json::to_string(&snapshot).unwrap();
        assert_eq!(
            json,
            r#"{"isInitialized":true,"watermark":"2026-01-01T00:00:00Z","entries":[{"mediaType":"movies","status":"plantowatch","watched_episodes_count":0,"total_episodes_count":0,"not_aired_episodes_count":0,"movie":{"ids":{}},"seasons":[]}],"playback":[],"rewatchRuns":[],"rewatchSessions":[],"rewatchSessionsComplete":false}"#
        );
        assert_eq!(
            serde_json::from_str::<SimklSyncSnapshot>(&json).unwrap(),
            snapshot
        );
        assert_eq!(
            serde_json::from_str::<SimklSyncSnapshot>("{}").unwrap(),
            SimklSyncSnapshot::default()
        );
    }

    #[test]
    fn all_items_tag_entries_with_their_type() {
        let response: SimklAllItemsResponse =
            serde_json::from_str(r#"{"movies":[{"movie":{"ids":{"simkl":1}}}],"anime":null}"#).unwrap();
        assert_eq!(response.present_types(), vec![SimklMediaType::Movies]);
        assert_eq!(
            response.entries_for(SimklMediaType::Movies)[0].media_type,
            SimklMediaType::Movies
        );
        assert!(response.entries_for(SimklMediaType::Shows).is_empty());
    }
}
