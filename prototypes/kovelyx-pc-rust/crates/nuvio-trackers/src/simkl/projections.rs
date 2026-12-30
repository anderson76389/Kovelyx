//! `SimklProjections.kt`, `SimklPlaybackReconciliation.kt` and `SimklAnimeWatchedFallback.kt`
//! at `upstream/Dev` @ `3bc13a527`: what a snapshot means for watched state, playback progress,
//! the Continue Watching exclusions and media references. The anime id preference
//! (`TrackingSettingsRepository.simklAnimeIdPreference`) is passed in by the caller.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::OnceLock;

use indexmap::{IndexMap, IndexSet};
use regex::Regex;

use super::models::{
    SimklAnimeIdPreference, SimklLibraryEntry, SimklListStatus, SimklMedia, SimklMediaType,
    SimklPlaybackSession, SimklSyncSnapshot, hides_continue_watching,
};
use crate::progress::{WatchProgressEntry, build_playback_video_id};
use crate::tracking::WatchProgressSource;
use crate::tracking_media::{
    TrackingCatalogReference, TrackingEpisode, TrackingExternalIds, TrackingMediaKind,
    TrackingMediaReference, extract_tracking_year, parse_tracking_external_ids, tracking_media_kind,
};
use crate::watched::{WatchedItem, watched_item_key};

/// `TrackingProviderId.SIMKL.storageId`.
pub const TRACKING_PROVIDER_ID: &str = "simkl";
/// `WatchProgressSourceSimklPlayback`.
pub use crate::progress::SOURCE_SIMKL_PLAYBACK;

/// `SimklWatchedProjection`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SimklWatchedProjection {
    pub items: Vec<WatchedItem>,
    pub fully_watched_series_keys: IndexSet<String>,
}

fn not_blank(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

impl SimklMedia {
    /// `toTrackingExternalIds`.
    pub fn to_tracking_external_ids(&self) -> TrackingExternalIds {
        let number = |key: &str| self.id_value(key).and_then(|value| value.parse::<i64>().ok());
        TrackingExternalIds {
            simkl: self.simkl_id_value().and_then(|value| value.parse::<i64>().ok()),
            imdb: self.id_value("imdb"),
            tmdb: number("tmdb"),
            tvdb: self.id_value("tvdb"),
            mal: number("mal"),
            anidb: number("anidb"),
            anilist: number("anilist"),
            kitsu: number("kitsu"),
            ..TrackingExternalIds::default()
        }
    }

    /// `canonicalContentId(animeIdPreference)`.
    pub fn canonical_content_id(&self, preference: SimklAnimeIdPreference) -> Option<String> {
        let value = |key: &str| not_blank(self.id_value(key));
        let has_anime_ids = value("mal").is_some() || value("kitsu").is_some() || value("anidb").is_some();
        if has_anime_ids {
            let preferred = match preference {
                SimklAnimeIdPreference::Mal => value("mal")
                    .map(|id| format!("mal:{id}"))
                    .or_else(|| value("kitsu").map(|id| format!("kitsu:{id}")))
                    .or_else(|| value("anidb").map(|id| format!("anidb:{id}"))),
                SimklAnimeIdPreference::Kitsu => value("kitsu")
                    .map(|id| format!("kitsu:{id}"))
                    .or_else(|| value("mal").map(|id| format!("mal:{id}")))
                    .or_else(|| value("anidb").map(|id| format!("anidb:{id}"))),
                SimklAnimeIdPreference::Tvdb => value("tvdb").map(|id| format!("tvdb:{id}")),
                SimklAnimeIdPreference::Imdb => None,
            };
            if preferred.is_some() {
                return preferred;
            }
        }
        value("imdb")
            .or_else(|| value("tmdb").map(|id| format!("tmdb:{id}")))
            .or_else(|| value("tvdb").map(|id| format!("tvdb:{id}")))
            .or_else(|| value("kitsu").map(|id| format!("kitsu:{id}")))
            .or_else(|| value("mal").map(|id| format!("mal:{id}")))
            .or_else(|| value("anidb").map(|id| format!("anidb:{id}")))
            .or_else(|| value("anilist").map(|id| format!("anilist:{id}")))
            .or_else(|| not_blank(self.simkl_id_value()).map(|id| format!("simkl:{id}")))
    }

    /// `alternateContentIds`: every id the title is known under (only the preferred anime ids
    /// with the MAL or Kitsu preference).
    pub fn alternate_content_ids(&self, preference: SimklAnimeIdPreference) -> IndexSet<String> {
        let value = |key: &str| not_blank(self.id_value(key));
        let prefixed = |key: &str| value(key).map(|id| format!("{key}:{id}"));
        let all = || {
            [
                value("imdb"),
                prefixed("tmdb"),
                prefixed("tvdb"),
                prefixed("mal"),
                prefixed("anidb"),
                prefixed("anilist"),
                prefixed("kitsu"),
                not_blank(self.simkl_id_value()).map(|id| format!("simkl:{id}")),
            ]
        };
        let ids: Vec<Option<String>> = match preference {
            SimklAnimeIdPreference::Imdb => all().to_vec(),
            SimklAnimeIdPreference::Mal => vec![prefixed("mal"), prefixed("kitsu"), prefixed("anidb")],
            SimklAnimeIdPreference::Kitsu => vec![prefixed("kitsu"), prefixed("mal"), prefixed("anidb")],
            SimklAnimeIdPreference::Tvdb => {
                let [imdb, tmdb, tvdb, mal, anidb, anilist, kitsu, simkl] = all();
                vec![tvdb, imdb, tmdb, mal, anidb, anilist, kitsu, simkl]
            }
        };
        ids.into_iter().flatten().collect()
    }

    /// `simklTrackingProviderItemId`.
    pub fn simkl_tracking_provider_item_id(&self) -> Option<String> {
        self.simkl_id_value()
            .and_then(|value| value.parse::<i64>().ok())
            .filter(|id| *id > 0)
            .map(|id| format!("simkl:{id}"))
    }
}

/// `simklPosterUrl`.
pub fn simkl_poster_url(path: Option<&str>) -> Option<String> {
    let normalized = path?.trim().trim_matches('/');
    (!normalized.trim().is_empty())
        .then(|| format!("https://wsrv.nl/?url=https://simkl.in/posters/{normalized}_m.webp&q=90"))
}

impl SimklLibraryEntry {
    /// `resolvedPosterUrl`.
    pub fn resolved_poster_url(&self) -> Option<String> {
        simkl_poster_url(self.media().and_then(|media| media.poster.as_deref())).or_else(|| {
            self.local_poster_url
                .as_deref()
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .map(str::to_string)
        })
    }

    /// `matchesContentId`.
    pub fn matches_content_id(&self, content_id: &str, preference: SimklAnimeIdPreference) -> bool {
        let Some(media) = self.media() else {
            return false;
        };
        if media
            .canonical_content_id(preference)
            .is_some_and(|id| id.eq_ignore_ascii_case(content_id))
        {
            return true;
        }
        let parsed = parse_tracking_external_ids(Some(content_id));
        let candidate = media.to_tracking_external_ids();
        (parsed.simkl.is_some() && parsed.simkl == candidate.simkl)
            || eq_ignore_case(&parsed.imdb, &candidate.imdb)
            || (parsed.tmdb.is_some() && parsed.tmdb == candidate.tmdb)
            || eq_ignore_case(&parsed.tvdb, &candidate.tvdb)
            || (parsed.mal.is_some() && parsed.mal == candidate.mal)
            || (parsed.anidb.is_some() && parsed.anidb == candidate.anidb)
            || (parsed.anilist.is_some() && parsed.anilist == candidate.anilist)
            || (parsed.kitsu.is_some() && parsed.kitsu == candidate.kitsu)
    }
}

fn eq_ignore_case(left: &Option<String>, right: &Option<String>) -> bool {
    match (left.as_deref(), right.as_deref()) {
        (Some(left), Some(right)) => !left.trim().is_empty() && left.eq_ignore_ascii_case(right),
        _ => false,
    }
}

/// `TrackingExternalIds.sharesIdentityWith`.
pub fn shares_identity(left: &TrackingExternalIds, right: &TrackingExternalIds) -> bool {
    (left.simkl.is_some() && left.simkl == right.simkl)
        || eq_ignore_case(&left.imdb, &right.imdb)
        || (left.tmdb.is_some() && left.tmdb == right.tmdb)
        || eq_ignore_case(&left.tvdb, &right.tvdb)
        || (left.mal.is_some() && left.mal == right.mal)
        || (left.anidb.is_some() && left.anidb == right.anidb)
        || (left.anilist.is_some() && left.anilist == right.anilist)
        || (left.kitsu.is_some() && left.kitsu == right.kitsu)
}

fn shares_anime_identity(left: &TrackingExternalIds, right: &TrackingExternalIds) -> bool {
    (left.mal.is_some() && left.mal == right.mal)
        || (left.anidb.is_some() && left.anidb == right.anidb)
        || (left.anilist.is_some() && left.anilist == right.anilist)
        || (left.kitsu.is_some() && left.kitsu == right.kitsu)
}

/// `buildSimklSourceUrl`.
pub fn build_simkl_source_url(media_type: SimklMediaType, media: &SimklMedia) -> Option<String> {
    let id = media
        .simkl_id_value()
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|id| *id > 0)?;
    let category = match media_type {
        SimklMediaType::Movies => "movies",
        SimklMediaType::Shows => "tv",
        SimklMediaType::Anime => "anime",
    };
    let slug = media
        .id_value("slug")
        .map(|slug| slug.trim().trim_matches('/').to_string())
        .filter(|slug| {
            !slug.trim().is_empty()
                && slug
                    .chars()
                    .all(|character| character.is_alphanumeric() || "-_.".contains(character))
        });
    Some(match slug {
        Some(slug) => format!("https://simkl.com/{category}/{id}/{slug}"),
        None => format!("https://simkl.com/{category}/{id}"),
    })
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_months(year: i64) -> [i64; 12] {
    let february = if is_leap_year(year) { 29 } else { 28 };
    [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
}

/// `parseSimklUtcEpochMs`: `yyyy-MM-ddTHH:mm:ss[.fraction]Z` from 1970 on.
pub fn parse_simkl_utc_epoch_ms(value: Option<&str>) -> Option<i64> {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| {
        Regex::new(r"(?i)^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d{1,9}))?Z$")
            .expect("valid Simkl timestamp pattern")
    });
    let captures = pattern.captures(value?.trim())?;
    let field = |index: usize| captures.get(index)?.as_str().parse::<i64>().ok();
    let (year, month, day) = (field(1)?, field(2)?, field(3)?);
    let (hour, minute, second) = (field(4)?, field(5)?, field(6)?);
    let millis = captures.get(7).map_or(0, |fraction| {
        let mut digits: String = fraction.as_str().chars().take(3).collect();
        while digits.len() < 3 {
            digits.push('0');
        }
        digits.parse::<i64>().unwrap_or(0)
    });
    if year < 1970
        || !(1..=12).contains(&month)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
    {
        return None;
    }
    let month_days = days_in_months(year);
    if !(1..=month_days[(month - 1) as usize]).contains(&day) {
        return None;
    }
    let mut days: i64 = (1970..year)
        .map(|current| if is_leap_year(current) { 366 } else { 365 })
        .sum();
    days += month_days[..(month - 1) as usize].iter().sum::<i64>();
    days += day - 1;
    Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1_000 + millis)
}

#[allow(clippy::too_many_arguments)]
fn watched_item(
    media: &SimklMedia,
    content_id: &str,
    content_type: &str,
    title: &str,
    poster: Option<String>,
    source_url: Option<String>,
    season: Option<i32>,
    episode: Option<i32>,
    marked_at: i64,
) -> WatchedItem {
    WatchedItem {
        id: content_id.to_string(),
        kind: content_type.to_string(),
        name: title.to_string(),
        poster,
        release_info: media.year.map(|year| year.to_string()),
        season,
        episode,
        video_id: None,
        tracking_provider_id: Some(TRACKING_PROVIDER_ID.to_string()),
        tracking_provider_item_id: media.simkl_tracking_provider_item_id(),
        tracking_source_url: source_url,
        marked_at_epoch_ms: marked_at,
    }
}

impl SimklSyncSnapshot {
    /// `toSimklWatchedProjection`.
    pub fn watched_projection(&self, preference: SimklAnimeIdPreference) -> SimklWatchedProjection {
        let mut items: Vec<WatchedItem> = Vec::new();
        let mut fully_watched: IndexSet<String> = IndexSet::new();
        for entry in &self.entries {
            let Some(media) = entry.media() else {
                continue;
            };
            let Some(content_id) = media.canonical_content_id(preference) else {
                continue;
            };
            let content_type = if entry.is_movie_entry() { "movie" } else { "series" };
            let title = media
                .title
                .clone()
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| content_id.clone());
            let poster = entry.resolved_poster_url();
            let source_url = build_simkl_source_url(entry.media_type, media);
            let last_watched_at = parse_simkl_utc_epoch_ms(entry.last_watched_at.as_deref())
                .or_else(|| parse_simkl_utc_epoch_ms(entry.added_to_watchlist_at.as_deref()))
                .unwrap_or(0);
            if entry.is_movie_entry() {
                if entry.last_watched_at.is_some() || entry.status == Some(SimklListStatus::Completed) {
                    items.push(watched_item(
                        media,
                        &content_id,
                        content_type,
                        &title,
                        poster,
                        source_url,
                        None,
                        None,
                        last_watched_at,
                    ));
                }
                continue;
            }
            let mut has_episode_history = false;
            for season in &entry.seasons {
                for episode in &season.episodes {
                    let Some(season_number) = episode
                        .tvdb
                        .as_ref()
                        .and_then(|tvdb| tvdb.season)
                        .or(season.number)
                    else {
                        continue;
                    };
                    let Some(episode_number) = episode
                        .tvdb
                        .as_ref()
                        .and_then(|tvdb| tvdb.episode)
                        .or(episode.number)
                    else {
                        continue;
                    };
                    let Some(watched_at) = parse_simkl_utc_epoch_ms(episode.watched_at.as_deref()) else {
                        continue;
                    };
                    has_episode_history = true;
                    items.push(watched_item(
                        media,
                        &content_id,
                        content_type,
                        &title,
                        poster.clone(),
                        source_url.clone(),
                        Some(season_number),
                        Some(episode_number),
                        watched_at,
                    ));
                }
            }
            if entry.status == Some(SimklListStatus::Completed) {
                fully_watched.insert(watched_item_key(content_type, &content_id, None, None));
                if !has_episode_history {
                    items.push(watched_item(
                        media,
                        &content_id,
                        content_type,
                        &title,
                        poster,
                        source_url,
                        None,
                        None,
                        last_watched_at,
                    ));
                }
            }
        }
        // `groupBy` keeps the first-seen order of the keys, `maxBy` the first of equal maxima.
        let mut newest: IndexMap<String, WatchedItem> = IndexMap::new();
        for item in items {
            let key = watched_item_key(&item.kind, &item.id, item.season, item.episode);
            match newest.get(&key) {
                Some(existing) if existing.marked_at_epoch_ms >= item.marked_at_epoch_ms => {}
                _ => {
                    newest.insert(key, item);
                }
            }
        }
        let mut items: Vec<WatchedItem> = newest.into_values().collect();
        items.sort_by_key(|item| std::cmp::Reverse(item.marked_at_epoch_ms));
        SimklWatchedProjection {
            items,
            fully_watched_series_keys: fully_watched,
        }
    }

    /// `animeAlternateWatchedKeys`.
    pub fn anime_alternate_watched_keys(&self, preference: SimklAnimeIdPreference) -> IndexSet<String> {
        let mut keys = IndexSet::new();
        for entry in &self.entries {
            if entry.media_type != SimklMediaType::Anime || entry.is_movie_entry() {
                continue;
            }
            let Some(media) = entry.media() else {
                continue;
            };
            let Some(content_id) = media.canonical_content_id(preference) else {
                continue;
            };
            let mut alternates = media.alternate_content_ids(preference);
            alternates.shift_remove(&content_id);
            if alternates.is_empty() {
                continue;
            }
            for season in &entry.seasons {
                for episode in &season.episodes {
                    let Some(season_number) = episode
                        .tvdb
                        .as_ref()
                        .and_then(|tvdb| tvdb.season)
                        .or(season.number)
                    else {
                        continue;
                    };
                    let Some(episode_number) = episode
                        .tvdb
                        .as_ref()
                        .and_then(|tvdb| tvdb.episode)
                        .or(episode.number)
                    else {
                        continue;
                    };
                    if episode.watched_at.is_none() {
                        continue;
                    }
                    for alternate in &alternates {
                        keys.insert(watched_item_key(
                            "series",
                            alternate,
                            Some(season_number),
                            Some(episode_number),
                        ));
                    }
                }
            }
            if entry.status == Some(SimklListStatus::Completed) {
                for alternate in &alternates {
                    keys.insert(watched_item_key("series", alternate, None, None));
                }
            }
        }
        keys
    }

    /// `movieAlternateWatchedKeys`.
    pub fn movie_alternate_watched_keys(&self, preference: SimklAnimeIdPreference) -> IndexSet<String> {
        let mut keys = IndexSet::new();
        for entry in &self.entries {
            if !entry.is_movie_entry() {
                continue;
            }
            if entry.last_watched_at.is_none() && entry.status != Some(SimklListStatus::Completed) {
                continue;
            }
            let Some(media) = entry.media() else {
                continue;
            };
            let Some(content_id) = media.canonical_content_id(preference) else {
                continue;
            };
            for alternate in media.alternate_content_ids(preference) {
                if alternate != content_id {
                    keys.insert(watched_item_key("movie", &alternate, None, None));
                }
            }
        }
        keys
    }

    /// `toSimklProgressEntries`: the newest playback per progress key, newest first.
    pub fn progress_entries(&self, preference: SimklAnimeIdPreference) -> Vec<WatchProgressEntry> {
        let mut newest: IndexMap<Option<String>, WatchProgressEntry> = IndexMap::new();
        for entry in self
            .playback
            .iter()
            .filter_map(|session| session.to_watch_progress_entry(&self.entries, preference))
        {
            match newest.get(&entry.progress_key) {
                Some(existing) if existing.last_updated_epoch_ms >= entry.last_updated_epoch_ms => {}
                _ => {
                    newest.insert(entry.progress_key.clone(), entry);
                }
            }
        }
        let mut entries: Vec<WatchProgressEntry> = newest.into_values().collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.last_updated_epoch_ms));
        entries
    }

    /// `toSimklShowIdSiblings`.
    pub fn show_id_siblings(&self, preference: SimklAnimeIdPreference) -> BTreeMap<String, BTreeSet<String>> {
        let mut siblings: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for entry in &self.entries {
            let Some(media) = entry.media() else {
                continue;
            };
            if entry.media_type == SimklMediaType::Movies {
                continue;
            }
            let keys = media.alternate_content_ids(preference);
            if keys.len() <= 1 {
                continue;
            }
            for key in &keys {
                siblings
                    .entry(key.clone())
                    .or_default()
                    .extend(keys.iter().filter(|other| *other != key).cloned());
            }
        }
        siblings
    }

    /// `mediaReference`.
    #[allow(clippy::too_many_arguments)]
    pub fn media_reference(
        &self,
        preference: SimklAnimeIdPreference,
        content_id: &str,
        content_type: &str,
        title: Option<&str>,
        release_info: Option<&str>,
        season: Option<i32>,
        episode: Option<i32>,
        episode_title: Option<&str>,
        video_id: Option<&str>,
        poster_url: Option<&str>,
    ) -> TrackingMediaReference {
        let entry = self
            .entries
            .iter()
            .find(|candidate| candidate.matches_content_id(content_id, preference));
        let media = entry.and_then(SimklLibraryEntry::media);
        let parsed = parse_tracking_external_ids(Some(content_id));
        let ids = media.map_or_else(
            || parsed.clone(),
            |media| media.to_tracking_external_ids().merge_missing(&parsed),
        );
        let kind = match entry.map(|entry| entry.media_type) {
            Some(SimklMediaType::Movies) => TrackingMediaKind::Movie,
            Some(SimklMediaType::Anime) => TrackingMediaKind::Anime,
            Some(SimklMediaType::Shows) => TrackingMediaKind::Show,
            None => tracking_media_kind(content_type, &ids),
        };
        let non_blank = |value: Option<&str>| {
            value
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        TrackingMediaReference {
            kind,
            title: media
                .and_then(|media| media.title.clone())
                .filter(|title| !title.trim().is_empty())
                .or_else(|| title.filter(|title| !title.trim().is_empty()).map(str::to_string)),
            year: media
                .and_then(|media| media.year)
                .or_else(|| extract_tracking_year(release_info)),
            ids,
            episode: episode.map(|number| TrackingEpisode {
                season,
                number,
                title: episode_title.map(str::to_string),
                ..TrackingEpisode::default()
            }),
            catalog: Some(TrackingCatalogReference {
                content_id: content_id.to_string(),
                content_type: content_type.to_string(),
                video_id: non_blank(video_id),
            }),
            poster_url: non_blank(poster_url),
        }
    }

    /// `enrichMediaReference`.
    pub fn enrich_media_reference(&self, reference: &TrackingMediaReference) -> TrackingMediaReference {
        let Some(entry) = self.entries.iter().find(|candidate| {
            candidate
                .media()
                .is_some_and(|media| shares_identity(&media.to_tracking_external_ids(), &reference.ids))
        }) else {
            return reference.clone();
        };
        let Some(media) = entry.media() else {
            return reference.clone();
        };
        let kind = match entry.media_type {
            SimklMediaType::Movies => TrackingMediaKind::Movie,
            SimklMediaType::Anime if entry.anime_type.as_deref() == Some("movie") => TrackingMediaKind::Movie,
            SimklMediaType::Shows => TrackingMediaKind::Show,
            SimklMediaType::Anime => TrackingMediaKind::Anime,
        };
        TrackingMediaReference {
            kind,
            title: media
                .title
                .clone()
                .filter(|title| !title.trim().is_empty())
                .or_else(|| reference.title.clone()),
            year: media.year.or(reference.year),
            ids: media.to_tracking_external_ids().merge_missing(&reference.ids),
            ..reference.clone()
        }
    }

    /// `resolveCanonicalContentId`: e.g. `mal:123` to the matching entry's canonical id.
    pub fn resolve_canonical_content_id(
        &self,
        content_id: &str,
        preference: SimklAnimeIdPreference,
    ) -> Option<String> {
        self.entries
            .iter()
            .find(|entry| entry.matches_content_id(content_id, preference))?
            .media()?
            .canonical_content_id(preference)
    }

    /// `reconcileWatchedPlayback`: drops playback a list status or a newer watched mark ends.
    pub fn reconcile_watched_playback(self, preference: SimklAnimeIdPreference) -> SimklSyncSnapshot {
        if self.playback.is_empty() {
            return self;
        }
        let watched = self.watched_projection(preference).items;
        let retained: Vec<SimklPlaybackSession> = self
            .playback
            .iter()
            .filter(|session| {
                !session
                    .to_watch_progress_entry(&self.entries, preference)
                    .is_some_and(|progress| {
                        self.entries
                            .iter()
                            .any(|entry| entry.hides_playback(&progress, preference))
                            || watched.iter().any(|item| supersedes(item, &progress))
                    })
            })
            .cloned()
            .collect();
        if retained.len() == self.playback.len() {
            self
        } else {
            SimklSyncSnapshot {
                playback: retained,
                ..self
            }
        }
    }

    /// `hiddenContentIndex`.
    pub fn hidden_content_index(&self, preference: SimklAnimeIdPreference) -> SimklHiddenContentIndex {
        let mut canonical_content_ids: IndexSet<String> = IndexSet::new();
        let mut external_identity_keys: HashSet<String> = HashSet::new();
        for entry in &self.entries {
            if !hides_continue_watching(entry.status) {
                continue;
            }
            let Some(media) = entry.media() else {
                continue;
            };
            if let Some(id) = media.canonical_content_id(preference) {
                canonical_content_ids.insert(id);
            }
            let ids = media.to_tracking_external_ids();
            external_identity_keys.extend(identity_keys(&ids));
        }
        SimklHiddenContentIndex {
            canonical_identity_keys: canonical_content_ids
                .iter()
                .map(|id| case_insensitive_identity(id))
                .collect(),
            canonical_content_ids,
            external_identity_keys,
        }
    }

    /// `isHiddenFromContinueWatching`.
    pub fn is_hidden_from_continue_watching(
        &self,
        content_id: &str,
        preference: SimklAnimeIdPreference,
    ) -> bool {
        self.hidden_content_index(preference).contains(content_id)
    }
}

/// Every identity key of a title's ids.
fn identity_keys(ids: &TrackingExternalIds) -> Vec<String> {
    let mut keys = Vec::new();
    if let Some(id) = ids.simkl {
        keys.push(format!("simkl:{id}"));
    }
    if let Some(id) = ids.imdb.as_deref().filter(|id| !id.trim().is_empty()) {
        keys.push(format!("imdb:{}", case_insensitive_identity(id)));
    }
    if let Some(id) = ids.tmdb {
        keys.push(format!("tmdb:{id}"));
    }
    if let Some(id) = ids.tvdb.as_deref().filter(|id| !id.trim().is_empty()) {
        keys.push(format!("tvdb:{}", case_insensitive_identity(id)));
    }
    for (prefix, id) in [
        ("mal", ids.mal),
        ("anidb", ids.anidb),
        ("anilist", ids.anilist),
        ("kitsu", ids.kitsu),
    ] {
        if let Some(id) = id {
            keys.push(format!("{prefix}:{id}"));
        }
    }
    keys
}

/// `caseInsensitiveIdentity`.
fn case_insensitive_identity(value: &str) -> String {
    value.chars().flat_map(char::to_lowercase).collect()
}

/// `SimklHiddenContentIndex`: titles in the On Hold or Dropped lists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SimklHiddenContentIndex {
    pub canonical_content_ids: IndexSet<String>,
    canonical_identity_keys: HashSet<String>,
    external_identity_keys: HashSet<String>,
}

impl SimklHiddenContentIndex {
    pub fn contains(&self, content_id: &str) -> bool {
        if self
            .canonical_identity_keys
            .contains(&case_insensitive_identity(content_id))
        {
            return true;
        }
        let ids = parse_tracking_external_ids(Some(content_id));
        let key = if let Some(id) = ids.simkl {
            format!("simkl:{id}")
        } else if let Some(id) = ids.imdb.as_deref().filter(|id| !id.trim().is_empty()) {
            format!("imdb:{}", case_insensitive_identity(id))
        } else if let Some(id) = ids.tmdb {
            format!("tmdb:{id}")
        } else if let Some(id) = ids.tvdb.as_deref().filter(|id| !id.trim().is_empty()) {
            format!("tvdb:{}", case_insensitive_identity(id))
        } else if let Some(id) = ids.mal {
            format!("mal:{id}")
        } else if let Some(id) = ids.anidb {
            format!("anidb:{id}")
        } else if let Some(id) = ids.anilist {
            format!("anilist:{id}")
        } else if let Some(id) = ids.kitsu {
            format!("kitsu:{id}")
        } else {
            return false;
        };
        self.external_identity_keys.contains(&key)
    }
}

/// `WatchedItem.supersedes`.
fn supersedes(item: &WatchedItem, progress: &WatchProgressEntry) -> bool {
    if !item.kind.eq_ignore_ascii_case(&progress.content_type) {
        return false;
    }
    if item.season != progress.season_number || item.episode != progress.episode_number {
        return false;
    }
    let same_provider_item = item
        .tracking_provider_item_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .is_some_and(|id| {
            progress
                .tracking_provider_item_id
                .as_deref()
                .is_some_and(|other| id.eq_ignore_ascii_case(other))
        });
    let same_content = item.id.eq_ignore_ascii_case(&progress.parent_meta_id);
    (same_provider_item || same_content) && item.marked_at_epoch_ms >= progress.last_updated_epoch_ms
}

impl SimklLibraryEntry {
    /// `hidesPlayback`.
    fn hides_playback(&self, progress: &WatchProgressEntry, preference: SimklAnimeIdPreference) -> bool {
        if !self.matches_content(
            &progress.parent_meta_id,
            progress.tracking_provider_item_id.as_deref(),
            preference,
        ) {
            return false;
        }
        if hides_continue_watching(self.status) {
            return true;
        }
        self.status == Some(SimklListStatus::Completed)
            && parse_simkl_utc_epoch_ms(self.last_watched_at.as_deref())
                .is_some_and(|completed_at| completed_at >= progress.last_updated_epoch_ms)
    }

    /// `matchesContent`.
    fn matches_content(
        &self,
        content_id: &str,
        tracking_provider_item_id: Option<&str>,
        preference: SimklAnimeIdPreference,
    ) -> bool {
        let provider_item_id = self.media().and_then(SimklMedia::simkl_tracking_provider_item_id);
        let same_provider_item = provider_item_id
            .is_some_and(|id| tracking_provider_item_id.is_some_and(|other| id.eq_ignore_ascii_case(other)));
        same_provider_item || self.matches_content_id(content_id, preference)
    }
}

impl SimklPlaybackSession {
    /// `toWatchProgressEntry`.
    pub fn to_watch_progress_entry(
        &self,
        library_entries: &[SimklLibraryEntry],
        preference: SimklAnimeIdPreference,
    ) -> Option<WatchProgressEntry> {
        let media = self.media()?;
        let parent_id = media.canonical_content_id(preference)?;
        let media_type = self.media_type();
        let is_anime_movie = media_type == SimklMediaType::Anime
            && (self.kind.as_deref() == Some("movie")
                || library_entries.iter().any(|entry| {
                    entry.media_type == SimklMediaType::Anime
                        && entry.anime_type.as_deref() == Some("movie")
                        && entry.media().is_some_and(|candidate| {
                            shares_identity(
                                &candidate.to_tracking_external_ids(),
                                &media.to_tracking_external_ids(),
                            )
                        })
                }));
        let is_movie = media_type == SimklMediaType::Movies
            || (media_type == SimklMediaType::Anime && self.episode.is_none())
            || is_anime_movie;
        let season = self
            .episode
            .as_ref()
            .and_then(|episode| episode.tvdb_season.or(episode.season));
        let episode_number = self
            .episode
            .as_ref()
            .and_then(|episode| episode.tvdb_number.or(episode.number));
        if !is_movie && episode_number.is_none() {
            return None;
        }
        let video_id = if is_movie {
            parent_id.clone()
        } else {
            build_playback_video_id(&parent_id, season, episode_number, None)
        };
        let progress = self.progress.clamp(0.0, 100.0);
        // A series reports the show's runtime, not the episode's: only movies get a duration.
        let duration_ms = if is_movie {
            media
                .runtime
                .filter(|runtime| *runtime > 0)
                .map_or(0, |runtime| i64::from(runtime) * 60_000)
        } else {
            0
        };
        let position_ms = if duration_ms > 0 {
            (duration_ms as f64 * progress / 100.0) as i64
        } else {
            0
        };
        let updated_at = parse_simkl_utc_epoch_ms(self.paused_at.as_deref())
            .or_else(|| parse_simkl_utc_epoch_ms(self.watched_at.as_deref()))
            .unwrap_or(0);
        let kind = if is_movie { "movie" } else { "series" };
        let title = media
            .title
            .clone()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| parent_id.clone());
        let mut entry = WatchProgressEntry::new(kind, &parent_id, kind, &video_id, &title);
        entry.poster = simkl_poster_url(media.poster.as_deref());
        entry.season_number = season;
        entry.episode_number = episode_number;
        entry.episode_title = self.episode.as_ref().and_then(|episode| episode.title.clone());
        entry.last_position_ms = position_ms;
        entry.duration_ms = duration_ms;
        entry.last_updated_epoch_ms = updated_at;
        // A session is a position Simkl can resume, not a finished watch: a playback that did not reach
        // its end is reported as a pause, whatever its percentage. A recorded watch arrives as history.
        entry.is_completed = false;
        entry.progress_percent = Some(progress as f32);
        entry.source = SOURCE_SIMKL_PLAYBACK.to_string();
        entry.tracking_provider_id = Some(TRACKING_PROVIDER_ID.to_string());
        entry.tracking_provider_item_id = media.simkl_tracking_provider_item_id();
        entry.tracking_source_url = build_simkl_source_url(media_type, media);
        entry.progress_key = Some(match self.id {
            Some(id) => format!("simkl-playback:{id}"),
            None => format!(
                "simkl-playback:{parent_id}:{}:{}",
                season.unwrap_or(-1),
                episode_number.unwrap_or(-1)
            ),
        });
        Some(entry)
    }
}

const ANIME_VIDEO_ID_PREFIXES: [&str; 4] = ["mal", "anidb", "anilist", "kitsu"];

/// `SimklAnimeVideoIdParts`.
struct AnimeVideoIdParts {
    prefix: String,
    id: i64,
    episode_number: Option<i32>,
}

/// `parseSimklAnimeVideoId`: `mal:42203:7` is episode 7 of `mal:42203`.
fn parse_anime_video_id(video_id: &str) -> Option<AnimeVideoIdParts> {
    let trimmed = video_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (prefix, rest) = trimmed.split_once(':').unwrap_or((trimmed, ""));
    let prefix = prefix.to_lowercase();
    if !ANIME_VIDEO_ID_PREFIXES.contains(&prefix.as_str()) {
        return None;
    }
    let (id, rest) = rest.split_once(':').unwrap_or((rest, ""));
    let id = id.parse::<i64>().ok()?;
    let episode_number = rest.split(':').next().and_then(|part| part.parse::<i32>().ok());
    Some(AnimeVideoIdParts {
        prefix,
        id,
        episode_number,
    })
}

/// `isWatchedByAnimeVideoId`: an episode of a franchise-parent page, resolved through the
/// anime id of its video id.
pub fn is_watched_by_anime_video_id(snapshot: &SimklSyncSnapshot, video_id: &str, episode: i32) -> bool {
    let Some(parsed) = parse_anime_video_id(video_id) else {
        return false;
    };
    let parsed_ids = parse_tracking_external_ids(Some(&format!("{}:{}", parsed.prefix, parsed.id)));
    let Some(entry) = snapshot.entries.iter().find(|entry| {
        entry.media_type == SimklMediaType::Anime
            && entry
                .media()
                .is_some_and(|media| shares_anime_identity(&media.to_tracking_external_ids(), &parsed_ids))
    }) else {
        return false;
    };
    let target = parsed.episode_number.unwrap_or(episode);
    entry.seasons.iter().any(|season| {
        season
            .episodes
            .iter()
            .any(|candidate| candidate.number == Some(target) && candidate.watched_at.is_some())
    })
}

/// `SimklAnimeWatchedFallback.isWatched`: Simkl's own history of a franchise-parent page, read
/// only while Simkl is the watched source; an optimistic removal hides the episode until the next
/// snapshot.
pub fn is_watched_by_anime_fallback(
    source: WatchProgressSource,
    snapshot: &SimklSyncSnapshot,
    optimistically_removed: &HashSet<String>,
    video_id: &str,
    episode: i32,
) -> bool {
    source == WatchProgressSource::Simkl
        && !optimistically_removed.contains(video_id)
        && is_watched_by_anime_video_id(snapshot, video_id, episode)
}

/// `TrackingMediaReference.resolveAnimeEpisodeForSimkl`: an anime episode with a per-season
/// anime video id is sent with that id and its flat episode number.
pub fn resolve_anime_episode_for_simkl(reference: &TrackingMediaReference) -> TrackingMediaReference {
    if reference.kind != TrackingMediaKind::Anime {
        return reference.clone();
    }
    let video_id = reference
        .catalog
        .as_ref()
        .and_then(|catalog| catalog.video_id.clone());
    if reference.episode.is_none() {
        let parsed = video_id.as_deref().and_then(parse_anime_video_id);
        if parsed.and_then(|parts| parts.episode_number).is_none() {
            return TrackingMediaReference {
                episode: Some(TrackingEpisode {
                    season: None,
                    number: 1,
                    ..TrackingEpisode::default()
                }),
                ..reference.clone()
            };
        }
    }
    let Some(parsed) = video_id.as_deref().and_then(parse_anime_video_id) else {
        return strip_anime_ids_if_seasoned(reference);
    };
    let Some(episode_number) = parsed.episode_number else {
        return strip_anime_ids_if_seasoned(reference);
    };
    let video_ids = parse_tracking_external_ids(Some(&format!("{}:{}", parsed.prefix, parsed.id)));
    TrackingMediaReference {
        ids: TrackingExternalIds {
            mal: video_ids.mal,
            anidb: video_ids.anidb,
            anilist: video_ids.anilist,
            kitsu: video_ids.kitsu,
            ..TrackingExternalIds::default()
        },
        episode: Some(match &reference.episode {
            Some(episode) => TrackingEpisode {
                season: None,
                number: episode_number,
                ..episode.clone()
            },
            None => TrackingEpisode {
                season: None,
                number: episode_number,
                ..TrackingEpisode::default()
            },
        }),
        ..reference.clone()
    }
}

/// `stripAnimeIdsIfSeasoned`.
fn strip_anime_ids_if_seasoned(reference: &TrackingMediaReference) -> TrackingMediaReference {
    let Some(season) = reference.episode.as_ref().and_then(|episode| episode.season) else {
        return reference.clone();
    };
    if season <= 0 {
        return reference.clone();
    }
    let ids = &reference.ids;
    if ids.mal.is_none()
        && ids.kitsu.is_none()
        && ids.anidb.is_none()
        && ids.anilist.is_none()
        && ids.simkl.is_none()
    {
        return reference.clone();
    }
    TrackingMediaReference {
        ids: TrackingExternalIds {
            mal: None,
            kitsu: None,
            anidb: None,
            anilist: None,
            simkl: None,
            ..ids.clone()
        },
        ..reference.clone()
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::super::models::*;
    use serde_json::json;

    pub fn media(title: &str, ids: serde_json::Value) -> SimklMedia {
        serde_json::from_value(json!({ "title": title, "ids": ids })).unwrap()
    }

    pub fn entry(
        media_type: SimklMediaType,
        media: SimklMedia,
        status: Option<SimklListStatus>,
    ) -> SimklLibraryEntry {
        let mut entry = SimklLibraryEntry {
            media_type,
            status,
            ..SimklLibraryEntry::default()
        };
        if media_type == SimklMediaType::Movies {
            entry.movie = Some(media);
        } else {
            entry.show = Some(media);
        }
        entry
    }
}

#[cfg(test)]
mod tests {
    use super::super::models::*;
    use super::test_support::*;
    use super::*;
    use serde_json::json;

    const IMDB: SimklAnimeIdPreference = SimklAnimeIdPreference::Imdb;

    #[test]
    fn timestamps_follow_the_strict_utc_pattern() {
        assert_eq!(
            parse_simkl_utc_epoch_ms(Some("1970-01-01T00:00:01Z")),
            Some(1_000)
        );
        assert_eq!(
            parse_simkl_utc_epoch_ms(Some("2024-02-29T12:00:00.5Z")),
            Some(1_709_208_000_500)
        );
        assert_eq!(parse_simkl_utc_epoch_ms(Some("2023-02-29T00:00:00Z")), None);
        assert_eq!(parse_simkl_utc_epoch_ms(Some("2024-01-01 00:00:00")), None);
        assert_eq!(parse_simkl_utc_epoch_ms(Some("1969-12-31T23:59:59Z")), None);
    }

    #[test]
    fn canonical_ids_follow_the_anime_preference() {
        let anime = media(
            "Anime",
            json!({"simkl": 7, "imdb": "tt9", "mal": "42", "kitsu": 8}),
        );
        assert_eq!(anime.canonical_content_id(IMDB).as_deref(), Some("tt9"));
        assert_eq!(
            anime.canonical_content_id(SimklAnimeIdPreference::Mal).as_deref(),
            Some("mal:42")
        );
        assert_eq!(
            anime
                .canonical_content_id(SimklAnimeIdPreference::Kitsu)
                .as_deref(),
            Some("kitsu:8")
        );
        assert_eq!(
            anime
                .canonical_content_id(SimklAnimeIdPreference::Tvdb)
                .as_deref(),
            Some("tt9")
        );
        assert_eq!(
            anime
                .alternate_content_ids(SimklAnimeIdPreference::Mal)
                .into_iter()
                .collect::<Vec<_>>(),
            vec!["mal:42", "kitsu:8"]
        );
        let simkl_only = media("Only", json!({"simkl_id": 3}));
        assert_eq!(simkl_only.canonical_content_id(IMDB).as_deref(), Some("simkl:3"));
        assert_eq!(
            build_simkl_source_url(
                SimklMediaType::Shows,
                &media("S", json!({"simkl": 3, "slug": "/the-show/"}))
            )
            .as_deref(),
            Some("https://simkl.com/tv/3/the-show")
        );
    }

    #[test]
    fn watched_projection_reads_movies_episodes_and_completed_shows() {
        let mut show = entry(
            SimklMediaType::Shows,
            media("Show", json!({"simkl": 10, "imdb": "tt10"})),
            Some(SimklListStatus::Completed),
        );
        show.seasons = serde_json::from_value(json!([{
            "number": 1,
            "episodes": [
                {"number": 1, "watched_at": "2024-01-01T00:00:00Z"},
                {"number": 2, "watched_at": "2024-01-02T00:00:00Z", "tvdb": {"season": 2, "episode": 5}},
                {"number": 3}
            ]
        }]))
        .unwrap();
        let mut movie = entry(
            SimklMediaType::Movies,
            media("Movie", json!({"imdb": "tt20"})),
            None,
        );
        movie.last_watched_at = Some("2024-03-01T00:00:00Z".into());
        let snapshot = SimklSyncSnapshot {
            entries: vec![
                show,
                movie,
                entry(
                    SimklMediaType::Shows,
                    media("Plan", json!({"imdb": "tt30"})),
                    Some(SimklListStatus::PlanToWatch),
                ),
            ],
            ..SimklSyncSnapshot::default()
        };
        let projection = snapshot.watched_projection(IMDB);
        let keys: Vec<String> = projection
            .items
            .iter()
            .map(|item| watched_item_key(&item.kind, &item.id, item.season, item.episode))
            .collect();
        assert_eq!(
            keys,
            vec!["movie:tt20:-1:-1", "series:tt10:2:5", "series:tt10:1:1"]
        );
        assert_eq!(
            projection
                .fully_watched_series_keys
                .into_iter()
                .collect::<Vec<_>>(),
            vec!["series:tt10:-1:-1"]
        );
        assert_eq!(
            projection.items[1].tracking_source_url.as_deref(),
            Some("https://simkl.com/tv/10")
        );
    }

    #[test]
    fn playback_becomes_progress_and_list_statuses_hide_it() {
        let session: SimklPlaybackSession = serde_json::from_value(json!({
            "id": 99,
            "progress": 83.5,
            "paused_at": "2024-05-01T10:00:00Z",
            "episode": {"season": 1, "number": 4, "tvdb_season": 2, "tvdb_number": 1, "title": "Ep"},
            "show": {"title": "Show", "runtime": 52, "ids": {"simkl": 10, "imdb": "tt10"}}
        }))
        .unwrap();
        let progress = session.to_watch_progress_entry(&[], IMDB).unwrap();
        assert_eq!(progress.video_id, "tt10:2:1");
        assert_eq!(progress.duration_ms, 0);
        // A paused playback past the bar is still a position to resume; a recorded watch is history.
        assert!(!progress.is_completed);
        assert!(!progress.is_effectively_completed());
        assert_eq!(progress.progress_percent, Some(83.5));
        assert_eq!(progress.progress_key.as_deref(), Some("simkl-playback:99"));
        assert_eq!(progress.source, SOURCE_SIMKL_PLAYBACK);
        let movie: SimklPlaybackSession = serde_json::from_value(json!({
            "progress": 50.0,
            "watched_at": "2024-05-01T10:00:00Z",
            "movie": {"title": "Movie", "runtime": 100, "ids": {"imdb": "tt20"}}
        }))
        .unwrap();
        let movie_progress = movie.to_watch_progress_entry(&[], IMDB).unwrap();
        assert_eq!(movie_progress.duration_ms, 6_000_000);
        assert_eq!(movie_progress.last_position_ms, 3_000_000);
        assert_eq!(
            movie_progress.progress_key.as_deref(),
            Some("simkl-playback:tt20:-1:-1")
        );

        let held = entry(
            SimklMediaType::Shows,
            media("Show", json!({"simkl": 10})),
            Some(SimklListStatus::OnHold),
        );
        let snapshot = SimklSyncSnapshot {
            entries: vec![held],
            playback: vec![session, movie],
            ..SimklSyncSnapshot::default()
        };
        assert!(snapshot.is_hidden_from_continue_watching("simkl:10", IMDB));
        assert!(!snapshot.is_hidden_from_continue_watching("tt20", IMDB));
        let reconciled = snapshot.reconcile_watched_playback(IMDB);
        assert_eq!(reconciled.playback.len(), 1);
        assert_eq!(
            reconciled.playback[0].movie.as_ref().unwrap().title.as_deref(),
            Some("Movie")
        );
    }

    #[test]
    fn newer_watched_marks_supersede_playback() {
        let mut movie_entry = entry(
            SimklMediaType::Movies,
            media("Movie", json!({"imdb": "tt20"})),
            Some(SimklListStatus::Completed),
        );
        movie_entry.last_watched_at = Some("2024-06-01T00:00:00Z".into());
        let playback: SimklPlaybackSession = serde_json::from_value(json!({
            "progress": 40.0,
            "paused_at": "2024-05-01T00:00:00Z",
            "movie": {"title": "Movie", "ids": {"imdb": "tt20"}}
        }))
        .unwrap();
        let snapshot = SimklSyncSnapshot {
            entries: vec![movie_entry],
            playback: vec![playback],
            ..SimklSyncSnapshot::default()
        };
        assert!(snapshot.reconcile_watched_playback(IMDB).playback.is_empty());
    }

    #[test]
    fn alternate_keys_siblings_and_references() {
        let mut anime = entry(
            SimklMediaType::Anime,
            media("Anime", json!({"simkl": 5, "imdb": "tt5", "mal": 50})),
            Some(SimklListStatus::Completed),
        );
        anime.seasons = serde_json::from_value(json!([{
            "number": 1, "episodes": [{"number": 2, "watched_at": "2024-01-01T00:00:00Z"}]
        }]))
        .unwrap();
        let snapshot = SimklSyncSnapshot {
            entries: vec![anime],
            ..SimklSyncSnapshot::default()
        };
        let keys = snapshot.anime_alternate_watched_keys(IMDB);
        assert!(keys.contains("series:mal:50:1:2"));
        assert!(keys.contains("series:simkl:5:-1:-1"));
        assert!(!keys.contains("series:tt5:1:2"));
        let siblings = snapshot.show_id_siblings(IMDB);
        assert_eq!(
            siblings["tt5"],
            BTreeSet::from(["mal:50".to_string(), "simkl:5".to_string()])
        );
        assert_eq!(
            snapshot.resolve_canonical_content_id("mal:50", IMDB).as_deref(),
            Some("tt5")
        );
        assert!(is_watched_by_anime_video_id(&snapshot, "mal:50:2", 9));
        assert!(!is_watched_by_anime_video_id(&snapshot, "mal:50:3", 2));
        // The fallback reads the Simkl history only while Simkl is the source.
        let none = HashSet::new();
        for source in [
            WatchProgressSource::Trakt,
            WatchProgressSource::Simkl,
            WatchProgressSource::NuvioSync,
            WatchProgressSource::MdbList,
        ] {
            assert_eq!(
                is_watched_by_anime_fallback(source, &snapshot, &none, "mal:50:2", 2),
                source == WatchProgressSource::Simkl,
                "{source:?}"
            );
        }
        let removed = HashSet::from(["mal:50:2".to_string()]);
        assert!(!is_watched_by_anime_fallback(
            WatchProgressSource::Simkl,
            &snapshot,
            &removed,
            "mal:50:2",
            2
        ));
        let reference = snapshot.media_reference(
            IMDB,
            "mal:50",
            "series",
            Some("Fallback"),
            Some("2020"),
            Some(1),
            Some(2),
            None,
            Some("mal:51:7"),
            None,
        );
        assert_eq!(reference.kind, TrackingMediaKind::Anime);
        assert_eq!(reference.title.as_deref(), Some("Anime"));
        assert_eq!(reference.year, Some(2020));
        assert_eq!(reference.ids.simkl, Some(5));
        let resolved = resolve_anime_episode_for_simkl(&reference);
        assert_eq!(resolved.ids.mal, Some(51));
        assert_eq!(resolved.ids.simkl, None);
        assert_eq!(resolved.ids.imdb, None);
        assert_eq!(
            resolved
                .episode
                .as_ref()
                .map(|episode| (episode.season, episode.number)),
            Some((None, 7))
        );
        let seasoned = TrackingMediaReference {
            catalog: None,
            ..reference
        };
        let stripped = resolve_anime_episode_for_simkl(&seasoned);
        assert_eq!(stripped.ids.mal, None);
        assert_eq!(stripped.ids.imdb.as_deref(), Some("tt5"));
    }
}
