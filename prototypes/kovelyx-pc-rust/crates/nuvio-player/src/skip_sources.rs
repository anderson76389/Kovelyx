//! The pure parts of `SkipIntroRepository.kt`, `SkipIntroApi.kt`, `SkipIntervalLookup.kt`,
//! `SimklIdResolver.kt`, the AniSkip/Anime-Skip/submit models of `SkipModels.kt` and
//! `ChapterSkipIntervals.kt` at `upstream/Dev` @ `3bc13a527`: which lookup a playing video uses,
//! how each provider's answer becomes skip intervals and how the providers are merged.

use std::collections::HashSet;
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::next_episode::SkipInterval;

/// `ANISKIP_BASE`.
pub const ANISKIP_BASE: &str = "https://api.aniskip.com/v2/";
/// `ANIMESKIP_BASE`.
pub const ANIMESKIP_BASE: &str = "https://api.anime-skip.com/";
/// `SKIP_INTERVAL_RESOLVE_TIMEOUT_MS` of the player.
pub const SKIP_INTERVAL_RESOLVE_TIMEOUT_MS: u64 = 15_000;

/// `SkipIntervalLookup`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipIntervalLookup {
    Imdb {
        imdb_id: String,
        season: i32,
        episode: i32,
    },
    Mal {
        mal_id: String,
        episode: i32,
    },
    Kitsu {
        kitsu_id: String,
        episode: i32,
    },
}

/// `resolveSkipIntervalLookup`.
pub fn resolve_skip_interval_lookup(
    video_id: Option<&str>,
    season: Option<i32>,
    episode: Option<i32>,
) -> Option<SkipIntervalLookup> {
    let normalized = video_id?.trim();
    if normalized.is_empty() {
        return None;
    }
    let parts: Vec<&str> = normalized.split(':').collect();
    let embedded_episode = || {
        (parts.len() >= 3)
            .then(|| parts.last().and_then(|value| value.parse::<i32>().ok()))
            .flatten()
    };
    let lower = normalized.to_lowercase();
    if lower.starts_with("mal:") || lower.starts_with("kitsu:") {
        let id = parts.get(1).filter(|value| !value.trim().is_empty())?.to_string();
        let episode = episode.or_else(embedded_episode)?;
        return Some(if lower.starts_with("mal:") {
            SkipIntervalLookup::Mal { mal_id: id, episode }
        } else {
            SkipIntervalLookup::Kitsu {
                kitsu_id: id,
                episode,
            }
        });
    }
    let first = parts.first()?;
    if first.to_lowercase().starts_with("tt") {
        let season = season.or_else(|| parts.get(1).and_then(|value| value.parse().ok()))?;
        let episode = episode.or_else(|| parts.get(2).and_then(|value| value.parse().ok()))?;
        return Some(SkipIntervalLookup::Imdb {
            imdb_id: first.to_string(),
            season,
            episode,
        });
    }
    None
}

/// `segmentCategory`.
pub fn segment_category(kind: &str) -> Option<&'static str> {
    match kind.to_lowercase().as_str() {
        "intro" | "op" | "mixed-op" => Some("opening"),
        "outro" | "ed" | "mixed-ed" | "credits" | "ending" => Some("ending"),
        "recap" => Some("recap"),
        _ => None,
    }
}

/// `mergeByPriority`: per category, the first provider with an interval wins; uncategorized
/// intervals are dropped.
pub fn merge_by_priority(provider_results: &[Vec<SkipInterval>]) -> Vec<SkipInterval> {
    let mut chosen: IndexMap<&'static str, SkipInterval> = IndexMap::new();
    for result in provider_results {
        for interval in result {
            let Some(category) = segment_category(&interval.kind) else {
                continue;
            };
            chosen.entry(category).or_insert_with(|| interval.clone());
        }
    }
    chosen.into_values().collect()
}

/// A movie id the skip lookup can use (`resolveMovieSkipImdbId`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MovieSkipId {
    Imdb(String),
    /// A TMDB movie id to resolve to IMDb.
    Tmdb(i64),
    /// A MAL or Kitsu id to resolve through Simkl (`source`, `id`).
    Anime(String, String),
}

static IMDB_PATTERN: LazyLock<Regex> = LazyLock::new(|| Regex::new("^tt[0-9]+$").expect("imdb pattern"));

/// Whether `value` is an IMDb id (`tt` and digits).
pub fn is_imdb_id(value: &str) -> bool {
    IMDB_PATTERN.is_match(value)
}

/// `resolveMovieSkipImdbId` without the network: an IMDb id of the content or video id first,
/// else the ids that must be resolved, in order.
pub fn movie_skip_ids(content_id: Option<&str>, video_id: Option<&str>) -> Vec<MovieSkipId> {
    let mut ids: Vec<String> = Vec::new();
    for id in [content_id, video_id].into_iter().flatten() {
        let id = id.trim().to_string();
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if let Some(imdb) = ids
        .iter()
        .map(|id| id.split(':').next().unwrap_or(id))
        .find(|candidate| is_imdb_id(candidate))
    {
        return vec![MovieSkipId::Imdb(imdb.to_string())];
    }
    ids.iter()
        .filter_map(|id| {
            let parts: Vec<&str> = id.split(':').collect();
            let value = parts
                .get(1)
                .filter(|value| !value.is_empty() && value.chars().all(|c| c.is_ascii_digit()))?;
            match parts[0].to_lowercase().as_str() {
                "tmdb" => value
                    .parse::<i64>()
                    .ok()
                    .filter(|id| *id > 0)
                    .map(MovieSkipId::Tmdb),
                source @ ("mal" | "kitsu") => Some(MovieSkipId::Anime(source.to_string(), value.to_string())),
                _ => None,
            }
        })
        .collect()
}

// ---- AniSkip ----

/// `AniSkipInterval`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AniSkipInterval {
    pub start_time: f64,
    pub end_time: f64,
}

/// `AniSkipResult`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AniSkipResult {
    pub interval: AniSkipInterval,
    pub skip_type: String,
}

/// `AniSkipResponse`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AniSkipResponse {
    pub found: bool,
    pub results: Option<Vec<AniSkipResult>>,
}

/// `getAniSkipTimes` URL.
pub fn aniskip_url(mal_id: &str, episode: i32) -> String {
    let types = "types=op&types=ed&types=recap&types=mixed-op&types=mixed-ed";
    format!("{ANISKIP_BASE}skip-times/{mal_id}/{episode}?{types}&episodeLength=0")
}

/// `fetchFromAniSkip`: the answer as intervals (nothing unless `found`).
pub fn aniskip_intervals(body: &str) -> Vec<SkipInterval> {
    let Ok(response) = serde_json::from_str::<AniSkipResponse>(body) else {
        return Vec::new();
    };
    if !response.found {
        return Vec::new();
    }
    response
        .results
        .unwrap_or_default()
        .into_iter()
        .map(|result| SkipInterval {
            start_time: result.interval.start_time,
            end_time: result.interval.end_time,
            kind: result.skip_type,
            provider: "aniskip".into(),
        })
        .collect()
}

// ---- Anime-Skip ----

/// `AnimeSkipTimestampType`.
#[derive(Debug, Clone, Deserialize)]
pub struct AnimeSkipTimestampType {
    pub name: String,
}

/// `AnimeSkipTimestamp`.
#[derive(Debug, Clone, Deserialize)]
pub struct AnimeSkipTimestamp {
    pub at: f64,
    #[serde(rename = "type")]
    pub kind: AnimeSkipTimestampType,
}

/// `AnimeSkipEpisode` (season and number come as strings).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AnimeSkipEpisode {
    pub season: Option<String>,
    pub number: Option<String>,
    pub base_duration: Option<f64>,
    pub timestamps: Option<Vec<AnimeSkipTimestamp>>,
}

/// `AnimeSkipShow`.
#[derive(Debug, Clone, Deserialize)]
pub struct AnimeSkipShow {
    pub id: String,
}

/// `AnimeSkipData`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AnimeSkipData {
    pub find_shows_by_external_id: Option<Vec<AnimeSkipShow>>,
    pub find_episodes_by_show_id: Option<Vec<AnimeSkipEpisode>>,
}

/// `AnimeSkipGraphqlResponse`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AnimeSkipGraphqlResponse {
    pub data: Option<AnimeSkipData>,
}

/// The GraphQL query that finds the Anime-Skip shows of an AniList id.
pub fn anime_skip_shows_query(anilist_id: &str) -> String {
    format!("{{ findShowsByExternalId(service: ANILIST, serviceId: \"{anilist_id}\") {{ id }} }}")
}

/// The GraphQL query that lists a show's episodes with their timestamps.
pub fn anime_skip_episodes_query(show_id: &str) -> String {
    format!(
        "{{ findEpisodesByShowId(showId: \"{show_id}\") {{ season number baseDuration timestamps {{ at type {{ name }} }} }} }}"
    )
}

/// The GraphQL request body.
pub fn anime_skip_body(query: &str) -> String {
    serde_json::json!({ "query": query }).to_string()
}

/// `toAnimeSkipIntervals`: each timestamp ends where the next begins; only an ending may run to
/// the end of the episode, and only when it starts in the second half (when the duration is known).
pub fn to_anime_skip_intervals(
    timestamps: &[AnimeSkipTimestamp],
    base_duration: Option<f64>,
) -> Vec<SkipInterval> {
    let mut sorted: Vec<&AnimeSkipTimestamp> = timestamps.iter().collect();
    sorted.sort_by(|left, right| left.at.total_cmp(&right.at));
    sorted
        .iter()
        .enumerate()
        .filter_map(|(index, timestamp)| {
            let kind = match timestamp.kind.name.to_lowercase().as_str() {
                "intro" | "new intro" => "op",
                "credits" | "new credits" => "ed",
                "mixed intro" => "mixed-op",
                "mixed credits" => "mixed-ed",
                "recap" => "recap",
                _ => return None,
            };
            let end_time = match sorted.get(index + 1) {
                Some(next) if next.at > timestamp.at => next.at,
                Some(_) => return None,
                None if segment_category(kind) == Some("ending")
                    && base_duration.is_none_or(|duration| timestamp.at >= duration / 2.0) =>
                {
                    f64::MAX
                }
                None => return None,
            };
            Some(SkipInterval {
                start_time: timestamp.at,
                end_time,
                kind: kind.into(),
                provider: "animeskip".into(),
            })
        })
        .collect()
}

/// `bestAnimeSkipIntervals`: the entry covering the most categories, then the most segments; the
/// earlier entry wins a tie.
pub fn best_anime_skip_intervals(episodes: &[&AnimeSkipEpisode]) -> Vec<SkipInterval> {
    let mut best: Option<(usize, usize, Vec<SkipInterval>)> = None;
    for episode in episodes {
        let intervals = to_anime_skip_intervals(
            episode.timestamps.as_deref().unwrap_or(&[]),
            episode.base_duration,
        );
        if intervals.is_empty() {
            continue;
        }
        let categories: HashSet<&str> = intervals
            .iter()
            .filter_map(|interval| segment_category(&interval.kind))
            .collect();
        let score = (categories.len(), intervals.len());
        if best
            .as_ref()
            .is_none_or(|(categories, count, _)| score > (*categories, *count))
        {
            best = Some((score.0, score.1, intervals));
        }
    }
    best.map(|(_, _, intervals)| intervals).unwrap_or_default()
}

/// `fetchFromAnimeSkip` for one show: the best entry for the episode (and season when given).
pub fn anime_skip_episode_intervals(
    body: &str,
    episode: i32,
    season: Option<i32>,
) -> Option<Vec<SkipInterval>> {
    let response = serde_json::from_str::<AnimeSkipGraphqlResponse>(body).ok()?;
    let episodes = response.data?.find_episodes_by_show_id?;
    let matching: Vec<&AnimeSkipEpisode> = episodes
        .iter()
        .filter(|candidate| {
            candidate
                .number
                .as_deref()
                .and_then(|value| value.parse::<i32>().ok())
                == Some(episode)
                && season.is_none_or(|season| {
                    candidate
                        .season
                        .as_deref()
                        .and_then(|value| value.parse::<i32>().ok())
                        == Some(season)
                })
        })
        .collect();
    Some(best_anime_skip_intervals(&matching))
}

/// The show ids of an Anime-Skip shows answer.
pub fn anime_skip_show_ids(body: &str) -> Vec<String> {
    serde_json::from_str::<AnimeSkipGraphqlResponse>(body)
        .ok()
        .and_then(|response| response.data)
        .and_then(|data| data.find_shows_by_external_id)
        .unwrap_or_default()
        .into_iter()
        .map(|show| show.id)
        .collect()
}

// ---- IntroDB submission ----

/// `SubmitIntroRequest`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SubmitIntroRequest {
    pub imdb_id: String,
    pub season: i32,
    pub episode: i32,
    pub start_sec: f64,
    pub end_sec: f64,
    pub start_ms: i64,
    pub end_ms: i64,
    pub segment_type: String,
}

impl SubmitIntroRequest {
    /// `SkipIntroRepository.submitIntro`'s request.
    pub fn new(
        imdb_id: &str,
        season: i32,
        episode: i32,
        start_sec: f64,
        end_sec: f64,
        segment_type: &str,
    ) -> Self {
        Self {
            imdb_id: imdb_id.to_string(),
            season,
            episode,
            start_sec,
            end_sec,
            start_ms: (start_sec * 1000.0) as i64,
            end_ms: (end_sec * 1000.0) as i64,
            segment_type: segment_type.to_string(),
        }
    }
}

/// `verifyIntroDbApiKey`: an empty submission answered 400 (payload rejected after the key
/// passed) or 200/201 means the key is valid.
pub fn introdb_key_valid_status(status: u16) -> bool {
    matches!(status, 200 | 201 | 400)
}

// ---- Simkl id resolution (`SimklIdResolver`) ----

/// `SimklIdResolver.ResolvedIds`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimklResolvedIds {
    pub simkl_id: i64,
    /// The Simkl path type: `movies`, `tv` or `anime`.
    pub kind: String,
    pub mal: Option<String>,
    pub anilist: Option<String>,
    pub kitsu: Option<String>,
    pub imdb: Option<String>,
    pub tvdb_season: Option<i32>,
}

/// `SimklIdResolver.EpisodeMapping`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimklEpisodeMapping {
    pub anime_episode: i32,
    pub tvdb_season: i32,
    pub tvdb_episode: i32,
}

fn json_content(value: Option<&Value>) -> Option<String> {
    let text = match value? {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => return None,
    };
    (!text.trim().is_empty()).then_some(text)
}

/// The first `/search/id` result (of the hinted type when given): its Simkl id and path type.
pub fn simkl_search_match(body: &str, content_type_hint: Option<&str>) -> Option<(i64, String)> {
    let results: Vec<Value> = serde_json::from_str(body).ok()?;
    let first = results.first()?;
    let matched = match content_type_hint {
        Some(hint) => {
            let expected: &[&str] = match hint.to_lowercase().as_str() {
                "movie" | "film" => &["movie"],
                "series" | "tv" | "show" | "tvshow" => &["show", "tv"],
                "anime" => &["anime"],
                _ => &[],
            };
            results
                .iter()
                .find(|entry| {
                    entry
                        .get("type")
                        .and_then(Value::as_str)
                        .is_some_and(|kind| expected.contains(&kind))
                })
                .unwrap_or(first)
        }
        None => first,
    };
    let simkl_id = matched.get("ids")?.get("simkl")?.as_i64()?;
    let kind = match matched.get("type").and_then(Value::as_str).unwrap_or("anime") {
        "movie" => "movies",
        "show" => "tv",
        _ => "anime",
    };
    Some((simkl_id, kind.to_string()))
}

/// The ids of a `/{type}/{id}?extended=full` answer.
pub fn simkl_details_ids(body: &str, simkl_id: i64, kind: &str) -> Option<SimklResolvedIds> {
    let details: Value = serde_json::from_str(body).ok()?;
    let ids = details.get("ids");
    let id = |key: &str| json_content(ids.and_then(|ids| ids.get(key)));
    Some(SimklResolvedIds {
        simkl_id,
        kind: kind.to_string(),
        mal: id("mal"),
        anilist: id("anilist"),
        kitsu: id("kitsu"),
        imdb: id("imdb"),
        tvdb_season: details
            .get("season")
            .and_then(Value::as_i64)
            .and_then(|season| i32::try_from(season).ok())
            .filter(|season| *season > 0),
    })
}

/// The anime-to-TVDB episode mapping of a `/{type}/episodes/{id}` answer.
pub fn simkl_episode_mapping(body: &str) -> Vec<SimklEpisodeMapping> {
    let Ok(episodes) = serde_json::from_str::<Vec<Value>>(body) else {
        return Vec::new();
    };
    let int = |value: Option<&Value>| {
        value
            .and_then(Value::as_i64)
            .and_then(|value| i32::try_from(value).ok())
    };
    episodes
        .iter()
        .filter_map(|episode| {
            let anime_episode = int(episode.get("episode"))?;
            let tvdb = episode.get("tvdb")?;
            let tvdb_season = int(tvdb.get("season"))?;
            let tvdb_episode = int(tvdb.get("episode"))?;
            (anime_episode > 0 && tvdb_season > 0 && tvdb_episode > 0).then_some(SimklEpisodeMapping {
                anime_episode,
                tvdb_season,
                tvdb_episode,
            })
        })
        .collect()
}

/// The `mapped_tvdb_seasons` of a `?extended=full_anime_seasons` answer: `(simkl id, tvdb season)`.
pub fn simkl_mapped_seasons(body: &str) -> Option<Vec<(i64, i32)>> {
    let details: Value = serde_json::from_str(body).ok()?;
    let seasons = details.get("mapped_tvdb_seasons")?.as_array()?;
    Some(
        seasons
            .iter()
            .filter_map(|entry| {
                let simkl_id = entry.get("simkl_id")?.as_i64().filter(|id| *id > 0)?;
                let season = entry
                    .get("tvdb_season")?
                    .as_i64()
                    .and_then(|season| i32::try_from(season).ok())
                    .filter(|season| *season > 0)?;
                Some((simkl_id, season))
            })
            .collect(),
    )
}

// ---- Chapters (`ChapterSkipIntervals`) ----

pub use crate::chapters::PlayerChapter;

const CHAPTER_MIN_DURATION_SEC: f64 = 5.0;
const CHAPTER_MAX_DURATION_SEC: f64 = 240.0;
/// `MAX_CREDITS_DURATION_SEC`: end credits of a movie run longer than an ending theme (PR #3104).
const CHAPTER_MAX_CREDITS_DURATION_SEC: f64 = 900.0;

// `SONG_SUFFIX` (PR #3104): a separator and the song title may follow, "Ending 13 - ...".
static OPENING_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)^\s*(op(ening)?)(\s*(credits|theme))?\s*\d*(\s*[-:|("\x{2013}\x{2014}]\s*.*)?\s*$"#)
        .expect("opening")
});
static ENDING_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)^\s*(ed|ending)(\s*(credits|theme))?\s*\d*(\s*[-:|("\x{2013}\x{2014}]\s*.*)?\s*$"#)
        .expect("ending")
});
static CREDITS_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*(end|closing)?\s*credits\s*$").expect("credits"));
static RECAP_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*(recap|previously(\s+on.*)?)\s*$").expect("recap"));
static INTRO_PATTERN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*intro\s*$").expect("intro"));
static POST_CREDITS_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(post|mid|after)[\s-]credits").expect("post credits"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChapterType {
    Opening,
    Ending,
    Credits,
    Recap,
    Intro,
    PostCredits,
}

impl ChapterType {
    fn skip_interval_type(self) -> &'static str {
        match self {
            Self::Opening | Self::Intro => "intro",
            Self::Ending | Self::Credits => "outro",
            Self::Recap => "recap",
            Self::PostCredits => "post-credits",
        }
    }
}

fn classify_chapter_title(title: Option<&str>) -> Option<ChapterType> {
    let title = title.filter(|title| !title.trim().is_empty())?;
    if POST_CREDITS_PATTERN.is_match(title) {
        Some(ChapterType::PostCredits)
    } else if OPENING_PATTERN.is_match(title) {
        Some(ChapterType::Opening)
    } else if ENDING_PATTERN.is_match(title) {
        Some(ChapterType::Ending)
    } else if CREDITS_PATTERN.is_match(title) {
        Some(ChapterType::Credits)
    } else if RECAP_PATTERN.is_match(title) {
        Some(ChapterType::Recap)
    } else if INTRO_PATTERN.is_match(title) {
        Some(ChapterType::Intro)
    } else {
        None
    }
}

/// `ChapterSkipIntervals.fromChapters`: chapters titled as a segment become intervals; "Intro"
/// is an opening only without a dedicated opening chapter.
pub fn chapter_skip_intervals(chapters: &[PlayerChapter], duration_ms: i64) -> Vec<SkipInterval> {
    if chapters.len() < 2 || duration_ms <= 0 {
        return Vec::new();
    }
    let classified: Vec<(&PlayerChapter, i64, Option<ChapterType>)> = chapters
        .iter()
        .enumerate()
        .map(|(index, chapter)| {
            let end_ms = chapters.get(index + 1).map_or(duration_ms, |next| next.start_ms);
            (chapter, end_ms, classify_chapter_title(chapter.title.as_deref()))
        })
        .collect();
    let has_explicit_opening = classified
        .iter()
        .any(|(_, _, kind)| *kind == Some(ChapterType::Opening));
    classified
        .into_iter()
        .filter_map(|(chapter, end_ms, kind)| {
            let kind = match kind? {
                ChapterType::Intro if has_explicit_opening => return None,
                ChapterType::Intro => ChapterType::Opening,
                other => other,
            };
            let start = chapter.start_ms as f64 / 1000.0;
            let end = end_ms as f64 / 1000.0;
            let duration = end - start;
            let max_duration = if kind == ChapterType::Credits {
                CHAPTER_MAX_CREDITS_DURATION_SEC
            } else {
                CHAPTER_MAX_DURATION_SEC
            };
            if duration < CHAPTER_MIN_DURATION_SEC
                || (kind != ChapterType::PostCredits && duration > max_duration)
            {
                return None;
            }
            Some(SkipInterval {
                start_time: start,
                end_time: end,
                kind: kind.skip_interval_type().into(),
                provider: "chapters".into(),
            })
        })
        .collect()
}

/// `mergeSkipIntervals`: chapters win per category, API intervals fill the gaps, uncategorized
/// ones are kept from both; for a movie with API data the API wins.
pub fn merge_skip_intervals(
    api_intervals: &[SkipInterval],
    chapter_intervals: &[SkipInterval],
    is_movie: bool,
) -> Vec<SkipInterval> {
    if chapter_intervals.is_empty() {
        return api_intervals.to_vec();
    }
    if api_intervals.is_empty() {
        return chapter_intervals.to_vec();
    }
    if is_movie {
        return api_intervals.to_vec();
    }
    let mut chosen: IndexMap<&'static str, SkipInterval> = IndexMap::new();
    for interval in chapter_intervals.iter().chain(api_intervals) {
        if let Some(category) = segment_category(&interval.kind) {
            chosen.entry(category).or_insert_with(|| interval.clone());
        }
    }
    let mut merged: Vec<SkipInterval> = chosen.into_values().collect();
    merged.extend(
        chapter_intervals
            .iter()
            .chain(api_intervals)
            .filter(|interval| segment_category(&interval.kind).is_none())
            .cloned(),
    );
    merged
}

#[cfg(test)]
#[path = "skip_sources_tests.rs"]
mod tests;
