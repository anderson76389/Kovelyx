//! `TrackingMedia.kt`, `TrackingRefreshIntent` (`TrackingReads.kt`) and the write models of
//! `TrackingWrites.kt` at `upstream/Dev` @ `3bc13a527`: the provider-neutral ids, media
//! references, history items and scrobble events the trackers read and write.

use regex::Regex;
use std::sync::LazyLock;

/// `TrackingMediaKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackingMediaKind {
    Movie,
    Show,
    Anime,
}

/// `TrackingRefreshIntent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackingRefreshIntent {
    /// Lifecycle, startup, reconnect, or other application-driven refresh.
    Automatic,
    /// An explicit user action, such as Sync now or pull-to-refresh.
    UserInitiated,
    /// A successful write or authentication change made the local snapshot stale.
    Invalidated,
}

/// `TrackingScrobbleAction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackingScrobbleAction {
    Start,
    Pause,
    Stop,
}

impl TrackingScrobbleAction {
    pub fn wire_value(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Pause => "pause",
            Self::Stop => "stop",
        }
    }
}

/// `TrackingHistoryItem`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackingHistoryItem {
    pub media: TrackingMediaReference,
    pub watched_at_epoch_ms: Option<i64>,
    /// The session a repeat viewing joins, for a tracker that keeps rewatches in sessions.
    pub rewatch_id: Option<i64>,
    /// A repeat viewing: such a tracker records a plain add of something watched as nothing.
    pub is_rewatch: bool,
}

impl TrackingHistoryItem {
    /// A first watch.
    pub fn new(media: TrackingMediaReference, watched_at_epoch_ms: Option<i64>) -> Self {
        Self {
            media,
            watched_at_epoch_ms,
            rewatch_id: None,
            is_rewatch: false,
        }
    }
}

/// `TrackingScrobbleEvent`.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackingScrobbleEvent {
    pub media: TrackingMediaReference,
    pub progress_percent: f64,
    /// Where the content really ends, in percent, when its credits marker is known.
    pub content_end_percent: Option<f64>,
    /// A playback no session owns (it began past the completion bar): only for the trackers that
    /// keep a "watching now" state of their own (`acceptsSessionlessScrobbles`).
    pub sessionless: bool,
    /// Whether the playback opened a session.
    pub has_playback_session: bool,
    pub start_progress_percent: Option<f64>,
    /// One run of the player for the item; 0 means unknown, and nothing is collapsed.
    pub playback_id: i64,
}

impl TrackingScrobbleEvent {
    /// The defaults of the upstream data class.
    pub fn new(media: TrackingMediaReference, progress_percent: f64) -> Self {
        Self {
            media,
            progress_percent,
            content_end_percent: None,
            sessionless: false,
            has_playback_session: false,
            start_progress_percent: None,
            playback_id: 0,
        }
    }
}

/// `TrackingListStatus`, kept on Nuvio library items too.
pub use nuvio_core::library::TrackingListStatus;

/// `TrackingMutationResolution`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackingMutationResolution {
    pub list_status: Option<TrackingListStatus>,
    pub media_kind: Option<TrackingMediaKind>,
    pub provider_subtype: Option<String>,
    /// What the account did with a write that asked for a repeat viewing.
    pub rewatch_status: Option<String>,
}

/// `TrackingMutationResult`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackingMutationResult {
    pub attempted_count: usize,
    pub not_found_count: usize,
    pub resolutions: Vec<TrackingMutationResolution>,
    /// The episodes a history write really marked.
    pub added_count: i32,
}

impl TrackingMutationResult {
    pub fn is_complete(&self) -> bool {
        self.not_found_count == 0
    }

    /// `resolvedListStatuses`.
    pub fn resolved_list_statuses(&self) -> Vec<TrackingListStatus> {
        self.resolutions
            .iter()
            .filter_map(|resolution| resolution.list_status)
            .collect()
    }
}

/// `TrackingLibraryTabKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TrackingLibraryTabKind {
    Watchlist,
    Personal,
    Status,
    External,
}

/// `LibraryListPrivacy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LibraryListPrivacy {
    Private,
    Link,
    Friends,
    Public,
}

/// `TrackingLibraryTab` (the provider id is implied by the provider that lists it).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackingLibraryTab {
    pub key: String,
    pub title: String,
    pub kind: TrackingLibraryTabKind,
    pub supported_content_types: Option<Vec<String>>,
    pub is_membership_destination: bool,
    pub description: Option<String>,
    pub privacy: Option<LibraryListPrivacy>,
}

impl TrackingLibraryTab {
    /// `supportsContentType`.
    pub fn supports_content_type(&self, content_type: &str) -> bool {
        self.supported_content_types.as_ref().is_none_or(|supported| {
            supported
                .iter()
                .any(|supported| supported.eq_ignore_ascii_case(content_type))
        })
    }
}

/// `TrackingExternalIds`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackingExternalIds {
    pub imdb: Option<String>,
    pub tmdb: Option<i64>,
    pub tvdb: Option<String>,
    pub trakt: Option<i64>,
    pub simkl: Option<i64>,
    pub mal: Option<i64>,
    pub anidb: Option<i64>,
    pub anilist: Option<i64>,
    pub kitsu: Option<i64>,
    pub mdblist: Option<String>,
}

fn present(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|value| !value.trim().is_empty())
}

impl TrackingExternalIds {
    pub fn has_any(&self) -> bool {
        present(&self.imdb)
            || self.tmdb.is_some()
            || present(&self.tvdb)
            || self.trakt.is_some()
            || self.simkl.is_some()
            || self.mal.is_some()
            || self.anidb.is_some()
            || self.anilist.is_some()
            || self.kitsu.is_some()
            || present(&self.mdblist)
    }

    pub fn merge_missing(&self, other: &TrackingExternalIds) -> TrackingExternalIds {
        TrackingExternalIds {
            imdb: self
                .imdb
                .clone()
                .filter(|value| !value.trim().is_empty())
                .or_else(|| other.imdb.clone()),
            tmdb: self.tmdb.or(other.tmdb),
            tvdb: self
                .tvdb
                .clone()
                .filter(|value| !value.trim().is_empty())
                .or_else(|| other.tvdb.clone()),
            trakt: self.trakt.or(other.trakt),
            simkl: self.simkl.or(other.simkl),
            mal: self.mal.or(other.mal),
            anidb: self.anidb.or(other.anidb),
            anilist: self.anilist.or(other.anilist),
            kitsu: self.kitsu.or(other.kitsu),
            mdblist: self.mdblist.clone().or_else(|| other.mdblist.clone()),
        }
    }
}

/// `TrackingEpisode`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct TrackingEpisode {
    pub season: Option<i32>,
    pub number: i32,
    pub title: Option<String>,
    pub tmdb_id: Option<i64>,
    pub tvdb_id: Option<i64>,
    pub uses_tvdb_season_mapping: bool,
}

/// `TrackingCatalogReference`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TrackingCatalogReference {
    pub content_id: String,
    pub content_type: String,
    pub video_id: Option<String>,
}

/// `TrackingMediaReference`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TrackingMediaReference {
    pub kind: TrackingMediaKind,
    pub title: Option<String>,
    pub year: Option<i32>,
    pub ids: TrackingExternalIds,
    pub episode: Option<TrackingEpisode>,
    pub catalog: Option<TrackingCatalogReference>,
    pub poster_url: Option<String>,
}

impl TrackingMediaReference {
    pub fn has_resolvable_identity(&self) -> bool {
        self.ids.has_any()
            || self
                .title
                .as_deref()
                .is_some_and(|title| !title.trim().is_empty())
    }

    pub fn stable_key(&self) -> String {
        let kind = match self.kind {
            TrackingMediaKind::Movie => "movie",
            TrackingMediaKind::Show => "show",
            TrackingMediaKind::Anime => "anime",
        };
        let ids = &self.ids;
        let id = ids
            .simkl
            .map(|value| format!("simkl:{value}"))
            .or_else(|| ids.imdb.as_ref().map(|value| format!("imdb:{value}")))
            .or_else(|| ids.tmdb.map(|value| format!("tmdb:{value}")))
            .or_else(|| ids.tvdb.as_ref().map(|value| format!("tvdb:{value}")))
            .or_else(|| ids.trakt.map(|value| format!("trakt:{value}")))
            .or_else(|| ids.mal.map(|value| format!("mal:{value}")))
            .or_else(|| ids.anidb.map(|value| format!("anidb:{value}")))
            .or_else(|| ids.anilist.map(|value| format!("anilist:{value}")))
            .or_else(|| ids.kitsu.map(|value| format!("kitsu:{value}")))
            .or_else(|| ids.mdblist.as_ref().map(|value| format!("mdblist:{value}")))
            .unwrap_or_else(|| {
                format!(
                    "title:{}:{}",
                    self.title.as_deref().unwrap_or("").trim().to_lowercase(),
                    self.year.unwrap_or(0)
                )
            });
        format!("{kind}:{id}")
    }
}

/// `parseTrackingExternalIds`: the canonical ids Nuvio receives from addons and tracker-backed
/// lists. An unprefixed number keeps its legacy Trakt meaning.
pub fn parse_tracking_external_ids(raw_value: Option<&str>) -> TrackingExternalIds {
    let Some(full) = raw_value.map(str::trim).filter(|value| !value.is_empty()) else {
        return TrackingExternalIds::default();
    };
    if full
        .get(..2)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("tt"))
    {
        return TrackingExternalIds {
            imdb: Some(full.split(':').next().unwrap_or(full).to_string()),
            ..TrackingExternalIds::default()
        };
    }
    let prefix = full.split(':').next().unwrap_or(full).to_lowercase();
    let value = full
        .split_once(':')
        .map(|(_, rest)| rest.split(':').next().unwrap_or(rest).trim().to_string())
        .unwrap_or_default();
    let text = || Some(value.clone()).filter(|value| !value.trim().is_empty());
    let number = || value.parse::<i64>().ok();
    let mut ids = TrackingExternalIds::default();
    match prefix.as_str() {
        "imdb" => ids.imdb = text(),
        "tmdb" => ids.tmdb = number(),
        "tvdb" => ids.tvdb = text(),
        "trakt" => ids.trakt = number(),
        "simkl" => ids.simkl = number(),
        "mal" => ids.mal = number(),
        "anidb" => ids.anidb = number(),
        "anilist" => ids.anilist = number(),
        "kitsu" => ids.kitsu = number(),
        "mdblist" => ids.mdblist = text(),
        _ => ids.trakt = full.parse::<i64>().ok(),
    }
    ids
}

/// `trackingMediaKind`.
pub fn tracking_media_kind(content_type: &str, ids: &TrackingExternalIds) -> TrackingMediaKind {
    let normalized = content_type.trim().to_lowercase();
    let has_anime_ids =
        ids.mal.is_some() || ids.anidb.is_some() || ids.anilist.is_some() || ids.kitsu.is_some();
    if has_anime_ids || normalized == "anime" {
        TrackingMediaKind::Anime
    } else if normalized == "movie" || normalized == "film" {
        TrackingMediaKind::Movie
    } else {
        TrackingMediaKind::Show
    }
}

static YEAR_PATTERN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(19|20)\d{2}").expect("regex"));

/// `extractTrackingYear`.
pub fn extract_tracking_year(value: Option<&str>) -> Option<i32> {
    YEAR_PATTERN.find(value?)?.as_str().parse().ok()
}

/// `buildTrackingMediaReference`.
#[allow(clippy::too_many_arguments)]
pub fn build_tracking_media_reference(
    content_type: &str,
    parent_meta_id: &str,
    video_id: Option<&str>,
    title: Option<&str>,
    release_info: Option<&str>,
    season_number: Option<i32>,
    episode_number: Option<i32>,
    episode_title: Option<&str>,
) -> TrackingMediaReference {
    let ids = parse_tracking_external_ids(Some(parent_meta_id))
        .merge_missing(&parse_tracking_external_ids(video_id));
    TrackingMediaReference {
        kind: tracking_media_kind(content_type, &ids),
        title: title
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        year: extract_tracking_year(release_info),
        ids,
        episode: episode_number.map(|number| TrackingEpisode {
            season: season_number,
            number,
            title: episode_title.map(str::to_string),
            ..TrackingEpisode::default()
        }),
        catalog: Some(TrackingCatalogReference {
            content_id: parent_meta_id.trim().to_string(),
            content_type: content_type.trim().to_string(),
            video_id: video_id
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
        }),
        poster_url: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_prefixed_and_legacy_ids() {
        assert_eq!(
            parse_tracking_external_ids(Some("tt0903747:1:2")).imdb.as_deref(),
            Some("tt0903747")
        );
        assert_eq!(parse_tracking_external_ids(Some("tmdb:1396")).tmdb, Some(1396));
        assert_eq!(
            parse_tracking_external_ids(Some("tvdb:81189")).tvdb.as_deref(),
            Some("81189")
        );
        assert_eq!(
            parse_tracking_external_ids(Some("mdblist:abc"))
                .mdblist
                .as_deref(),
            Some("abc")
        );
        assert_eq!(parse_tracking_external_ids(Some("12345")).trakt, Some(12345));
        assert!(!parse_tracking_external_ids(Some("kitsu:x")).has_any());
        assert!(!parse_tracking_external_ids(None).has_any());
    }

    #[test]
    fn builds_references_with_catalog_identity() {
        let reference = build_tracking_media_reference(
            "series",
            "tt0903747",
            Some("tt0903747:1:2"),
            Some(" Breaking Bad "),
            Some("2008–2013"),
            Some(1),
            Some(2),
            None,
        );
        assert_eq!(reference.kind, TrackingMediaKind::Show);
        assert_eq!(reference.title.as_deref(), Some("Breaking Bad"));
        assert_eq!(reference.year, Some(2008));
        assert_eq!(reference.episode.as_ref().map(|episode| episode.number), Some(2));
        assert_eq!(reference.stable_key(), "show:imdb:tt0903747");
        assert_eq!(
            reference.catalog.unwrap().video_id.as_deref(),
            Some("tt0903747:1:2")
        );
    }
}
