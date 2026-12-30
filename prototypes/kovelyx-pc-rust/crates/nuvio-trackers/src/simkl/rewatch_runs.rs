//! `SimklRewatchRuns.kt` at `upstream/Dev` @ `7ecfd69ec`: reads the rewatch sessions of an account
//! and keeps the ones that look like a run.
//!
//! Simkl keeps a rewatch in its own session and never moves the canonical watch position, so the
//! sessions are the only place that knows where the run is. Only a session the account still reports
//! as running is read. Its episodes have to form a chain of consecutive numbers inside one season,
//! and the chain holding the most recently rewatched episode is the run.
//!
//! The sessions of one series can sit on several Simkl items (an anime lists each season as its own
//! item). They meet under the series id, in the catalogue's season numbers.

use std::collections::{BTreeSet, HashMap, HashSet};

use indexmap::IndexMap;

use super::models::{
    SimklAnimeIdPreference, SimklEpisodeMapping, SimklLibraryEntry, SimklMedia, SimklSyncSnapshot,
};
use super::mutations::to_simkl_media;
use super::projections::parse_simkl_utc_epoch_ms;
use crate::rewatch::RewatchRunPosition;
use crate::tracking_media::{TrackingMediaKind, TrackingMediaReference};

/// `(season, episode)`.
type EpisodeNumber = (i32, i32);

/// `ACTIVE_REWATCH_STATUS`: the state of the session a run continues in; only that one is pinned.
const ACTIVE_REWATCH_STATUS: &str = "active";

impl SimklLibraryEntry {
    /// `isRunningRewatchSession`: the account reports the session as still running.
    pub fn is_running_rewatch_session(&self) -> bool {
        self.is_rewatch
            && self
                .rewatch_status
                .as_deref()
                .is_some_and(|status| status.trim().eq_ignore_ascii_case(ACTIVE_REWATCH_STATUS))
    }

    fn canonical_content_id(&self, preference: SimklAnimeIdPreference) -> Option<String> {
        self.media()?
            .canonical_content_id(preference)
            .filter(|id| !id.is_empty())
    }

    fn matches(&self, target: &SimklMedia) -> bool {
        self.media().is_some_and(|media| media.matches_target(target))
    }

    fn watched_at_epoch_ms(&self) -> i64 {
        parse_simkl_utc_epoch_ms(self.last_watched_at.as_deref()).unwrap_or(i64::MIN)
    }

    /// Whether an episode carries a watched date at all: some answers have only the counts.
    pub(super) fn has_watched_episode_rows(&self) -> bool {
        self.seasons
            .iter()
            .flat_map(|season| &season.episodes)
            .any(|episode| episode.watched_at.is_some())
    }
}

/// `completeOrNull`: a mapping that names both a season and an episode.
fn complete(mapping: Option<&SimklEpisodeMapping>) -> Option<EpisodeNumber> {
    let mapping = mapping?;
    Some((mapping.season?, mapping.episode.filter(|episode| *episode > 0)?))
}

/// `SimklRewatchItems`: which catalogue seasons the account's Simkl items hold, for the writes. The
/// rows are matched by the Simkl id only: the seasons of one anime share their IMDb and TVDB ids.
struct RewatchItems(HashMap<String, HashSet<i32>>);

impl RewatchItems {
    fn new(library: &[SimklLibraryEntry]) -> Self {
        let mut seasons = HashMap::new();
        for entry in library.iter().filter(|entry| !entry.is_rewatch) {
            if let Some(id) = entry.media().and_then(SimklMedia::simkl_id_value) {
                seasons.entry(id).or_insert_with(|| {
                    entry
                        .seasons
                        .iter()
                        .flat_map(|season| &season.episodes)
                        .filter_map(|episode| complete(episode.tvdb.as_ref()))
                        .map(|(season, _)| season)
                        .collect()
                });
            }
        }
        Self(seasons)
    }

    /// `coversCatalogueSeason`: an item the library has no mapping for is not ruled out.
    fn covers(&self, session: &SimklLibraryEntry, season: i32) -> bool {
        session
            .media()
            .and_then(SimklMedia::simkl_id_value)
            .and_then(|id| self.0.get(&id))
            .is_none_or(|seasons| seasons.is_empty() || seasons.contains(&season))
    }
}

/// `RewatchedEpisode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RewatchedEpisode {
    number: EpisodeNumber,
    watched_at: Option<i64>,
}

/// `rewatchedEpisodeRows`: every episode of a session in the numbering its rows use, with its
/// catalogue number; dated with the row's date when it has none.
fn session_rows(entry: &SimklLibraryEntry) -> Vec<(RewatchedEpisode, EpisodeNumber)> {
    let row_watched_at = parse_simkl_utc_epoch_ms(entry.last_watched_at.as_deref());
    let mut rows = Vec::new();
    for season in &entry.seasons {
        for episode in &season.episodes {
            let Some(number) = episode.number.filter(|number| *number > 0) else {
                continue;
            };
            let own = (season.number.unwrap_or(0), number);
            rows.push((
                RewatchedEpisode {
                    number: own,
                    watched_at: parse_simkl_utc_epoch_ms(episode.watched_at.as_deref()).or(row_watched_at),
                },
                complete(episode.tvdb.as_ref()).unwrap_or(own),
            ));
        }
    }
    rows
}

/// `rewatchedEpisodes`: in the numbering of the session rows, which the writes use.
fn native_episodes(entry: &SimklLibraryEntry) -> impl Iterator<Item = EpisodeNumber> {
    session_rows(entry).into_iter().map(|(own, _)| own.number)
}

/// `catalogueRewatchedEpisodes`: in the catalogue's numbering, by the TVDB mapping of the read.
fn catalogue_episodes(entry: &SimklLibraryEntry) -> impl Iterator<Item = RewatchedEpisode> {
    session_rows(entry)
        .into_iter()
        .map(|(own, number)| RewatchedEpisode { number, ..own })
}

/// `deriveSimklRewatchRuns`: the runs, the latest first; none while they are not offered.
pub fn derive_rewatch_runs(
    sessions: &[SimklLibraryEntry],
    offer_runs: bool,
    preference: SimklAnimeIdPreference,
) -> Vec<RewatchRunPosition> {
    if !offer_runs {
        return Vec::new();
    }
    let mut by_content: IndexMap<String, Vec<&SimklLibraryEntry>> = IndexMap::new();
    for entry in sessions.iter().filter(|entry| entry.is_running_rewatch_session()) {
        if let Some(id) = entry.canonical_content_id(preference) {
            by_content.entry(id).or_default().push(entry);
        }
    }
    let mut runs: Vec<RewatchRunPosition> = by_content
        .into_iter()
        .filter_map(|(content_id, rows)| build_run(content_id, &rows))
        .collect();
    runs.sort_by_key(|run| std::cmp::Reverse(run.marked_at_epoch_ms));
    runs
}

/// `buildRewatchRun`.
fn build_run(content_id: String, rows: &[&SimklLibraryEntry]) -> Option<RewatchRunPosition> {
    // `newestPerEpisode`: one row per episode, with its latest date.
    let mut episodes: IndexMap<EpisodeNumber, Option<i64>> = IndexMap::new();
    for episode in rows.iter().flat_map(|row| catalogue_episodes(row)) {
        let latest = episodes.entry(episode.number).or_insert(episode.watched_at);
        *latest = (*latest).max(episode.watched_at);
    }
    let (newest, watched_at) = episodes
        .iter()
        .max_by_key(|(number, watched_at)| (watched_at.unwrap_or(i64::MIN), **number))
        .map(|(number, watched_at)| (*number, *watched_at))?;
    // The end of the chain of consecutive episodes the newest one is in.
    let mut position = newest;
    while episodes.contains_key(&(position.0, position.1 + 1)) {
        position.1 += 1;
    }
    let mut match_keys = Vec::new();
    for key in rows
        .iter()
        .filter_map(|row| row.media())
        .flat_map(|media| rewatch_match_keys(media, &content_id))
    {
        if !match_keys.contains(&key) {
            match_keys.push(key);
        }
    }
    Some(RewatchRunPosition {
        marked_at_epoch_ms: watched_at
            .or_else(|| episodes.get(&position).copied().flatten())
            .unwrap_or(0),
        content_id,
        match_keys,
        season_number: position.0,
        episode_number: position.1,
    })
}

/// `rewatchMatchKeys`: every id form a card or a dismissal of the series may carry.
fn rewatch_match_keys(media: &SimklMedia, content_id: &str) -> Vec<String> {
    let mut keys = vec![content_id.to_owned()];
    if let Some(imdb) = media.id_value("imdb") {
        keys.push(format!("imdb:{imdb}"));
        keys.insert(1, imdb);
    }
    for key in ["tmdb", "tvdb"] {
        keys.extend(media.id_value(key).map(|value| format!("{key}:{value}")));
    }
    keys.extend(media.simkl_id_value().map(|value| format!("simkl:{value}")));
    for key in ["mal", "kitsu", "anidb", "anilist"] {
        keys.extend(media.id_value(key).map(|value| format!("{key}:{value}")));
    }
    keys
}

/// `runningRewatchSessions`: the only rows of a read the snapshot keeps.
fn running_sessions(entries: &[SimklLibraryEntry]) -> impl Iterator<Item = &SimklLibraryEntry> {
    entries.iter().filter(|entry| entry.is_running_rewatch_session())
}

/// `mergeRewatchSessions`: the rows of the items a read mentions replace what was stored for them;
/// the other items keep their sessions.
pub fn merge_rewatch_sessions(
    read: &[SimklLibraryEntry],
    stored: &[SimklLibraryEntry],
) -> Vec<SimklLibraryEntry> {
    let changed: HashSet<String> = read.iter().filter_map(SimklLibraryEntry::stable_key).collect();
    let mut merged: Vec<SimklLibraryEntry> = stored
        .iter()
        .filter(|entry| entry.stable_key().is_none_or(|key| !changed.contains(&key)))
        .chain(running_sessions(read))
        .cloned()
        .collect();
    merged.sort_by_cached_key(|entry| {
        (
            entry.stable_key().unwrap_or_default(),
            entry.rewatch_id.unwrap_or(0),
        )
    });
    merged
}

/// `runningRewatchSessionsOf`: on every Simkl item of the series.
fn running_sessions_of<'a>(
    sessions: &'a [SimklLibraryEntry],
    content_id: &'a str,
    preference: SimklAnimeIdPreference,
) -> impl Iterator<Item = &'a SimklLibraryEntry> {
    running_sessions(sessions).filter(move |entry| {
        entry
            .canonical_content_id(preference)
            .is_some_and(|id| id.eq_ignore_ascii_case(content_id))
    })
}

/// `rewatchedCatalogueEpisodesOf`: what the running rewatch of a series has covered, in the
/// catalogue's numbering.
pub fn rewatched_catalogue_episodes_of(
    sessions: &[SimklLibraryEntry],
    content_id: &str,
    preference: SimklAnimeIdPreference,
) -> BTreeSet<EpisodeNumber> {
    running_sessions_of(sessions, content_id, preference)
        .flat_map(catalogue_episodes)
        .map(|episode| episode.number)
        .collect()
}

/// `rewatchSessionHolds`: whether the running session of the item holds the episode a mark wrote.
/// A flat anime session can list its episodes without a season; then a number found once decides.
pub fn rewatch_session_holds(
    sessions: &[SimklLibraryEntry],
    content_id: &str,
    kind: TrackingMediaKind,
    season: Option<i32>,
    episode: i32,
    preference: SimklAnimeIdPreference,
) -> bool {
    let anime = kind == TrackingMediaKind::Anime;
    let mapped = |entry: &SimklLibraryEntry| {
        entry
            .seasons
            .iter()
            .flat_map(|season| &season.episodes)
            .any(|episode| complete(episode.tvdb.as_ref()).is_some())
    };
    if anime
        && let Some(season) = season.filter(|season| *season > 0)
        && running_sessions_of(sessions, content_id, preference).any(mapped)
    {
        return rewatched_catalogue_episodes_of(sessions, content_id, preference)
            .contains(&(season, episode));
    }
    let rewatched: BTreeSet<EpisodeNumber> = running_sessions_of(sessions, content_id, preference)
        .flat_map(native_episodes)
        .collect();
    rewatched.contains(&(season.unwrap_or(0), episode))
        || (anime && rewatched.iter().filter(|(_, number)| *number == episode).count() == 1)
}

/// `flatAnimeWriteHolds`: whether the item a flat anime write named holds the episode. Only that
/// item's sessions answer: the other seasons of the series number their episodes from 1 as well.
pub fn flat_anime_write_holds(
    sessions: &[SimklLibraryEntry],
    media: &TrackingMediaReference,
    episode: i32,
) -> bool {
    let target = to_simkl_media(media);
    running_sessions(sessions)
        .filter(|entry| entry.matches(&target))
        .any(|entry| native_episodes(entry).any(|(_, number)| number == episode))
}

/// `rewatchSessionEnded`: a read shows the session a write was pinned to as ended, which is as final
/// an answer as the episode itself.
pub fn rewatch_session_ended(sessions: &[SimklLibraryEntry], rewatch_id: i64) -> bool {
    sessions.iter().any(|entry| {
        entry.is_rewatch
            && entry.rewatch_id == Some(rewatch_id)
            && entry
                .rewatch_status
                .as_deref()
                .is_some_and(|status| !status.trim().is_empty())
            && !entry.is_running_rewatch_session()
    })
}

impl SimklSyncSnapshot {
    /// `markContinuesRunningRewatch`: a mark is the next step of the running run. Only read where
    /// the account returned no watched episode rows: with rows, an exact miss is a first watch.
    pub fn mark_continues_running_rewatch(
        &self,
        media: &TrackingMediaReference,
        preference: SimklAnimeIdPreference,
    ) -> bool {
        let Some(episode) = &media.episode else {
            return false;
        };
        let target = to_simkl_media(media);
        let Some(entry) = self.entries.iter().find(|entry| entry.matches(&target)) else {
            return false;
        };
        if entry.has_watched_episode_rows() {
            return false;
        }
        let catalog_id = media.catalog.as_ref().map(|catalog| catalog.content_id.as_str());
        let target_id = target.canonical_content_id(preference);
        let Some(run) = self
            .rewatch_runs
            .iter()
            .find(|run| run.matches(catalog_id) || run.matches(target_id.as_deref()))
        else {
            return false;
        };
        let season = episode.season.unwrap_or(0);
        if rewatched_catalogue_episodes_of(&self.rewatch_sessions, &run.content_id, preference)
            .contains(&(season, episode.number))
        {
            return true;
        }
        let is_next = episode.number == run.episode_number + 1;
        if run.season_number == 0 {
            return season == 0 && is_next;
        }
        episode.season == Some(run.season_number) && is_next
    }
}

/// `runningSessionsForWrite`: the running sessions of the item a write lands on. With the library,
/// the sessions of the whole series count, on the items it maps to the written season only.
fn sessions_for_write<'a>(
    sessions: &'a [SimklLibraryEntry],
    media: &TrackingMediaReference,
    season: Option<i32>,
    library: &[SimklLibraryEntry],
    preference: SimklAnimeIdPreference,
) -> Vec<&'a SimklLibraryEntry> {
    let target = to_simkl_media(media);
    let running: Vec<&SimklLibraryEntry> = running_sessions(sessions).collect();
    let direct = |entry: &&SimklLibraryEntry| entry.matches(&target);
    let Some(season) = season.filter(|season| *season > 0 && !library.is_empty()) else {
        return running.into_iter().filter(direct).collect();
    };
    let items = RewatchItems::new(library);
    let series: HashSet<String> = library
        .iter()
        .filter(|row| !row.is_rewatch && row.matches(&target))
        .filter_map(|row| row.canonical_content_id(preference))
        .map(|id| id.to_lowercase())
        .collect();
    let of_series = |entry: &&SimklLibraryEntry| {
        entry
            .canonical_content_id(preference)
            .is_some_and(|id| series.contains(&id.to_lowercase()))
    };
    // The item's own sessions first: they win a tie of the dates.
    let (own, others): (Vec<_>, Vec<_>) = running.into_iter().partition(direct);
    own.into_iter()
        .chain(others.into_iter().filter(of_series))
        .filter(|session| items.covers(session, season))
        .collect()
}

/// `maxByOrNull { lastWatchedAt }?.rewatchId`: the first of the latest sessions.
fn latest_session_id<'a>(sessions: impl IntoIterator<Item = &'a SimklLibraryEntry>) -> Option<i64> {
    sessions
        .into_iter()
        .reduce(|best, candidate| {
            if candidate.watched_at_epoch_ms() > best.watched_at_epoch_ms() {
                candidate
            } else {
                best
            }
        })?
        .rewatch_id
}

/// `activeRewatchSessionId`: the running session a repeat viewing of this item joins.
pub fn active_rewatch_session_id(
    sessions: &[SimklLibraryEntry],
    media: &TrackingMediaReference,
    library: &[SimklLibraryEntry],
    preference: SimklAnimeIdPreference,
) -> Option<i64> {
    let season = media.episode.as_ref().and_then(|episode| episode.season);
    latest_session_id(sessions_for_write(sessions, media, season, library, preference))
}

/// `newestHolding`: the latest of these sessions that holds the episode. A catalogue season can be
/// another item's own season 1, so the catalogue's numbering is read as well.
fn newest_holding(sessions: &[&SimklLibraryEntry], season: Option<i32>, episode: i32) -> Option<i64> {
    latest_session_id(sessions.iter().copied().filter(|entry| match season {
        None => native_episodes(entry).any(|(_, number)| number == episode),
        Some(season) => {
            native_episodes(entry).any(|number| number == (season, episode))
                || catalogue_episodes(entry).any(|rewatched| rewatched.number == (season, episode))
        }
    }))
}

/// `activeRewatchSessionIdForRemoval`: the session a removal may name. A show must name its season;
/// an anime may be listed flat, so its own number and then the catalogue's are tried without one.
pub fn active_rewatch_session_id_for_removal(
    sessions: &[SimklLibraryEntry],
    media: &TrackingMediaReference,
    season: Option<i32>,
    episode: i32,
    anime_episode: Option<i32>,
    library: &[SimklLibraryEntry],
    preference: SimklAnimeIdPreference,
) -> Option<i64> {
    let anime = media.kind == TrackingMediaKind::Anime;
    if season.is_none() && !anime {
        return None;
    }
    let candidates = sessions_for_write(sessions, media, season, library, preference);
    newest_holding(&candidates, season, episode).or_else(|| {
        anime
            .then(|| {
                [anime_episode, Some(episode)]
                    .into_iter()
                    .flatten()
                    .find_map(|number| newest_holding(&candidates, None, number))
            })
            .flatten()
    })
}

#[cfg(test)]
#[path = "rewatch_runs_tests.rs"]
mod tests;
