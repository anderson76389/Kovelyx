//! `WatchProgressEntry` and its rules (`WatchProgressModels`, `WatchProgressRules`,
//! `WatchingPolicies`, `SeriesContinuity`).

use crate::completion::{completion_fraction_for, local_completion_threshold_for};
use crate::identity::{newest_by_progress_key, resolve_progress_for_video};
use crate::kotlin_cmp;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

/// `WatchProgressCompletionPercentThreshold`.
pub const COMPLETION_PERCENT_THRESHOLD: f32 = 90.0;
/// `WatchProgressSourceLocal`.
pub const SOURCE_LOCAL: &str = "local";
/// `WatchProgressSourceTraktHistory`.
pub const SOURCE_TRAKT_HISTORY: &str = "trakt_history";
/// `WatchProgressSourceTraktShowProgress`.
pub const SOURCE_TRAKT_SHOW_PROGRESS: &str = "trakt_show_progress";
/// `WatchProgressSourceMdbListPlayback`.
pub const SOURCE_MDBLIST_PLAYBACK: &str = "mdblist_playback";
/// `WatchProgressSourceSimklPlayback`.
pub const SOURCE_SIMKL_PLAYBACK: &str = "simkl_playback";
/// `DefaultContinueWatchingLimit` / `ContinueWatchingLimit`.
pub const CONTINUE_WATCHING_LIMIT: usize = 20;

/// `CompletionThresholdFraction`.
const COMPLETION_THRESHOLD_FRACTION: f64 = 0.90;
/// `ProgressStoreThresholdMs`.
const PROGRESS_STORE_THRESHOLD_MS: i64 = 1_000;
/// `MinRealContentDurationMs`: shorter streams are error or placeholder clips.
const MIN_REAL_CONTENT_DURATION_MS: i64 = 121_000;
/// `ServerStreams.GROUP_PREFIX` (`ServerStreams.kt:45, 115`): the addon id of media-server sources.
const SERVER_SOURCE_PREFIX: &str = "server:";
/// `percentOnlyResumeProviders` (`PlayerPercentResume.kt:11-14`): the storage ids of MDBList and
/// Simkl.
const PERCENT_ONLY_RESUME_PROVIDERS: [&str; 2] = ["mdblist", "simkl"];

fn default_source() -> String {
    SOURCE_LOCAL.to_owned()
}

/// `WatchProgressEntry`, serialized with the upstream field names so stored payloads match.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchProgressEntry {
    pub content_type: String,
    pub parent_meta_id: String,
    pub parent_meta_type: String,
    pub video_id: String,
    pub title: String,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub season_number: Option<i32>,
    #[serde(default)]
    pub episode_number: Option<i32>,
    #[serde(default)]
    pub episode_title: Option<String>,
    #[serde(default)]
    pub episode_thumbnail: Option<String>,
    pub last_position_ms: i64,
    pub duration_ms: i64,
    pub last_updated_epoch_ms: i64,
    #[serde(default)]
    pub provider_name: Option<String>,
    #[serde(default)]
    pub provider_addon_id: Option<String>,
    #[serde(default)]
    pub last_stream_title: Option<String>,
    #[serde(default)]
    pub last_stream_subtitle: Option<String>,
    #[serde(default)]
    pub pause_description: Option<String>,
    #[serde(default)]
    pub last_source_url: Option<String>,
    #[serde(default)]
    pub is_completed: bool,
    #[serde(default)]
    pub progress_percent: Option<f32>,
    /// `completionFraction`: where this playback counts as finished, when the app knew it (the
    /// credits marker, or the progress source's higher threshold).
    #[serde(default)]
    pub completion_fraction: Option<f32>,
    #[serde(default = "default_source")]
    pub source: String,
    #[serde(default)]
    pub tracking_provider_id: Option<String>,
    #[serde(default)]
    pub tracking_provider_item_id: Option<String>,
    #[serde(default)]
    pub tracking_source_url: Option<String>,
    /// Stable server/storage identity; `video_id` remains the playback identity.
    #[serde(default)]
    pub progress_key: Option<String>,
    #[serde(default)]
    pub excluded_next_up_seasons: BTreeSet<i32>,
}

impl WatchProgressEntry {
    /// A bare entry with the required fields; tests and records fill the rest.
    pub fn new(
        content_type: &str,
        parent_meta_id: &str,
        parent_meta_type: &str,
        video_id: &str,
        title: &str,
    ) -> Self {
        Self {
            content_type: content_type.into(),
            parent_meta_id: parent_meta_id.into(),
            parent_meta_type: parent_meta_type.into(),
            video_id: video_id.into(),
            title: title.into(),
            logo: None,
            poster: None,
            background: None,
            season_number: None,
            episode_number: None,
            episode_title: None,
            episode_thumbnail: None,
            last_position_ms: 0,
            duration_ms: 0,
            last_updated_epoch_ms: 0,
            provider_name: None,
            provider_addon_id: None,
            last_stream_title: None,
            last_stream_subtitle: None,
            pause_description: None,
            last_source_url: None,
            is_completed: false,
            progress_percent: None,
            completion_fraction: None,
            source: default_source(),
            tracking_provider_id: None,
            tracking_provider_item_id: None,
            tracking_source_url: None,
            progress_key: None,
            excluded_next_up_seasons: BTreeSet::new(),
        }
    }

    pub fn normalized_progress_percent(&self) -> Option<f32> {
        self.progress_percent.map(|percent| percent.clamp(0.0, 100.0))
    }

    pub fn is_effectively_completed(&self) -> bool {
        self.is_completed || (!self.is_provider_playback_position() && self.is_completed_by_position())
    }

    /// `isCompletedByPosition`: the percentage, or the position against the credits marker when the
    /// app knew one.
    fn is_completed_by_position(&self) -> bool {
        self.normalized_progress_percent()
            .is_some_and(|percent| percent >= COMPLETION_PERCENT_THRESHOLD)
            || (self.duration_ms > 0
                && is_progress_complete(
                    self.last_position_ms,
                    self.duration_ms,
                    false,
                    self.completion_fraction.map(f64::from),
                ))
    }

    /// `isProviderPlaybackPosition`: a paused row of a provider that judges completion itself stays
    /// a resume point at any percentage; a recorded watch arrives as history.
    fn is_provider_playback_position(&self) -> bool {
        matches!(
            self.source.as_str(),
            SOURCE_MDBLIST_PLAYBACK | SOURCE_SIMKL_PLAYBACK
        )
    }

    pub fn progress_fraction(&self) -> f32 {
        if let Some(percent) = self.normalized_progress_percent() {
            return (percent / 100.0).clamp(0.0, 1.0);
        }
        if self.duration_ms > 0 {
            (self.last_position_ms as f32 / self.duration_ms as f32).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// The `removeDismissedNextUpKeysForContent` gate of `upsertPlaybackProgress`
    /// (`WatchProgressRepository.kt:1413-1415`): a playback row of a `series` title clears the
    /// title's next-up dismissals, whether the row is then stored or cleared.
    pub fn clears_next_up_dismissals(&self) -> bool {
        self.parent_meta_type.eq_ignore_ascii_case("series")
    }

    pub fn is_episode(&self) -> bool {
        self.season_number.is_some() && self.episode_number.is_some()
    }

    pub fn is_resumable(&self) -> bool {
        !self.is_effectively_completed()
    }

    /// `isPercentOnlyResume` (`PlayerPercentResume.kt:11-18`): a MDBList or Simkl row keeps only a
    /// percentage; its position is that share of the provider's runtime, not of the stream.
    pub fn is_percent_only_resume(&self) -> bool {
        self.tracking_provider_id
            .as_deref()
            .is_some_and(|provider| PERCENT_ONLY_RESUME_PROVIDERS.contains(&provider))
            && self.normalized_progress_percent().unwrap_or(0.0) > 0.0
    }

    /// `playerResumePositionMs` (`PlayerPercentResume.kt:21-22`): the position the player may
    /// start from, none for a percent-only row.
    pub fn player_resume_position_ms(&self) -> i64 {
        if self.is_percent_only_resume() {
            0
        } else {
            self.last_position_ms.max(0)
        }
    }

    /// `normalizedCompletion`: derives the completed flag at the 90 % threshold and keeps the
    /// upstream position (rewriting it to the duration made a pulled 94 % row oscillate).
    pub fn normalized_completion(&self) -> Self {
        let completed = self.is_effectively_completed();
        let position = self.last_position_ms.max(0);
        let percent = match self.normalized_progress_percent() {
            Some(percent) => Some(percent),
            None if completed && self.duration_ms <= 0 => Some(100.0),
            None => None,
        };
        if completed == self.is_completed
            && position == self.last_position_ms
            && percent == self.progress_percent
        {
            return self.clone();
        }
        Self {
            last_position_ms: position,
            is_completed: completed,
            progress_percent: percent,
            ..self.clone()
        }
    }

    /// `resolveResumePosition`.
    pub fn resolve_resume_position(&self, actual_duration_ms: i64) -> i64 {
        if actual_duration_ms <= 0 {
            return self.last_position_ms.max(0);
        }
        if self.duration_ms > 0 && self.last_position_ms > 0 {
            return self.last_position_ms.clamp(0, actual_duration_ms);
        }
        if let Some(percent) = self.normalized_progress_percent() {
            let fraction = (percent / 100.0).clamp(0.0, 1.0);
            return (actual_duration_ms as f32 * fraction) as i64;
        }
        self.last_position_ms.max(0)
    }

    /// `shouldUseAsCompletedSeedForContinueWatching`.
    pub fn should_use_as_completed_seed_for_continue_watching(&self) -> bool {
        let entry = self.normalized_completion();
        !is_malformed_next_up_seed_content_id(&entry.parent_meta_id) && entry.is_effectively_completed()
    }

    /// `shouldTreatAsInProgressForContinueWatching`.
    pub fn is_in_progress_for_continue_watching(&self) -> bool {
        let entry = self.normalized_completion();
        if entry.is_effectively_completed() {
            return false;
        }
        let started = entry.last_position_ms > 0
            || entry
                .normalized_progress_percent()
                .is_some_and(|percent| percent > 0.0);
        started && entry.source != SOURCE_TRAKT_HISTORY && entry.source != SOURCE_TRAKT_SHOW_PROGRESS
    }
}

/// `isMalformedNextUpSeedContentId`.
pub fn is_malformed_next_up_seed_content_id(content_id: &str) -> bool {
    matches!(
        content_id.trim().to_lowercase().as_str(),
        "" | "tmdb" | "imdb" | "trakt" | "tmdb:" | "imdb:" | "trakt:"
    )
}

/// `WatchProgressSnapshotConflictToleranceMs`.
const SNAPSHOT_CONFLICT_TOLERANCE_MS: i64 = 1_000;

/// `shouldReplaceProgressSnapshotEntry`: a newer row wins, except that an in-progress row only
/// replaces a completed one (and the other way round) when it is current enough.
pub fn should_replace_progress_snapshot_entry(
    existing: &WatchProgressEntry,
    candidate: &WatchProgressEntry,
) -> bool {
    let existing = existing.normalized_completion();
    let candidate = candidate.normalized_completion();
    let existing_in_progress = existing.is_in_progress_for_continue_watching();
    let candidate_in_progress = candidate.is_in_progress_for_continue_watching();
    if existing_in_progress != candidate_in_progress {
        let (in_progress, completed) = if candidate_in_progress {
            (&candidate, &existing)
        } else {
            (&existing, &candidate)
        };
        let current_enough = in_progress.last_updated_epoch_ms
            >= completed.last_updated_epoch_ms - SNAPSHOT_CONFLICT_TOLERANCE_MS;
        return if candidate_in_progress {
            current_enough
        } else {
            !current_enough
        };
    }
    candidate.last_updated_epoch_ms > existing.last_updated_epoch_ms
}

/// `WatchProgressPlaybackSession`: what the player knows about the item it plays.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WatchProgressPlaybackSession {
    pub profile_id: i32,
    pub content_type: String,
    pub parent_meta_id: String,
    pub parent_meta_type: String,
    pub video_id: String,
    pub title: String,
    /// The catalog meta's IMDb id (`metaUiState.meta?.imdbId`), used for media-server scrobbles.
    pub imdb_id: Option<String>,
    pub logo: Option<String>,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub season_number: Option<i32>,
    pub episode_number: Option<i32>,
    pub episode_title: Option<String>,
    pub episode_thumbnail: Option<String>,
    pub provider_name: Option<String>,
    pub provider_addon_id: Option<String>,
    pub last_stream_title: Option<String>,
    pub last_stream_subtitle: Option<String>,
    pub pause_description: Option<String>,
    pub last_source_url: Option<String>,
}

/// What ends a playback besides the app's own 90 %, both in percent.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PlaybackCompletion {
    /// `contentEndPercent`: the credits marker.
    pub content_end_percent: Option<f64>,
    /// `completionThresholdPercent` of the active progress source.
    pub source_threshold_percent: Option<f64>,
}

impl PlaybackCompletion {
    /// The higher of the credits marker and the source's threshold; a playback that ended is over
    /// for the source too.
    fn fraction(&self, ended: bool) -> Option<f64> {
        let source = local_completion_threshold_for(self.source_threshold_percent).filter(|_| !ended);
        match (completion_fraction_for(self.content_end_percent), source) {
            (Some(content), Some(source)) => Some(content.max(source)),
            (content, source) => content.or(source),
        }
    }
}

impl WatchProgressPlaybackSession {
    /// The entry `upsert` builds from a playback snapshot, or `None` when the position is not
    /// worth storing (`shouldStoreWatchProgress`, unless it completed).
    pub fn entry_at(
        &self,
        position_ms: i64,
        duration_ms: i64,
        ended: bool,
        now_ms: i64,
    ) -> Option<WatchProgressEntry> {
        self.entry_with(
            position_ms,
            duration_ms,
            ended,
            now_ms,
            PlaybackCompletion::default(),
        )
    }

    /// `entry_at` with what is known about where the playback ends.
    pub fn entry_with(
        &self,
        position_ms: i64,
        duration_ms: i64,
        ended: bool,
        now_ms: i64,
        completion: PlaybackCompletion,
    ) -> Option<WatchProgressEntry> {
        let position = position_ms.max(0);
        let duration = duration_ms.max(0);
        let completion_fraction = completion.fraction(ended);
        let completed = is_progress_complete(position, duration, ended, completion_fraction);
        if !completed && !should_store_progress(position, duration) {
            return None;
        }
        let entry = WatchProgressEntry {
            logo: self.logo.clone(),
            poster: self.poster.clone(),
            background: self.background.clone(),
            season_number: self.season_number,
            episode_number: self.episode_number,
            episode_title: self.episode_title.clone(),
            episode_thumbnail: self.episode_thumbnail.clone(),
            last_position_ms: if completed && duration > 0 {
                duration
            } else {
                position
            },
            duration_ms: duration,
            last_updated_epoch_ms: now_ms,
            provider_name: self.provider_name.clone(),
            provider_addon_id: self.provider_addon_id.clone(),
            last_stream_title: self.last_stream_title.clone(),
            last_stream_subtitle: self.last_stream_subtitle.clone(),
            pause_description: self.pause_description.clone(),
            // `lastSourceUrl = activeSourceUrl.takeUnless { isServerSourceId(activeProviderAddonId) }`
            // (`PlayerScreenRuntimePlaybackActions.kt:105`): a media-server URL carries the server's
            // token and stays out of the row; the session keeps it for the player.
            last_source_url: self.last_source_url.clone().filter(|_| {
                !self
                    .provider_addon_id
                    .as_deref()
                    .is_some_and(|addon| addon.starts_with(SERVER_SOURCE_PREFIX))
            }),
            is_completed: completed,
            completion_fraction: completion_fraction.map(|fraction| fraction as f32),
            ..WatchProgressEntry::new(
                &self.content_type,
                &self.parent_meta_id,
                &self.parent_meta_type,
                &self.video_id,
                &self.title,
            )
        };
        Some(entry.normalized_completion())
    }

    /// The session of another episode of the same title (`applyEpisodeStreamMetadata`,
    /// `PlayerScreenRuntimeSourceActions.kt:688-713`): `playbackSession` keeps the profile, the
    /// title, its artwork and ids (`PlayerScreenRuntimePlaybackActions.kt:80-106`) and takes the
    /// episode's identity, title, thumbnail and overview. The source fields stay those of the
    /// current stream until the caller sets the new one.
    pub fn for_episode(&self, video_id: &str, video: &nuvio_core::meta::MetaVideo) -> Self {
        Self {
            video_id: video_id.to_owned(),
            season_number: video.season,
            episode_number: video.episode,
            episode_title: Some(video.title.clone()).filter(|title| !title.trim().is_empty()),
            episode_thumbnail: video.thumbnail.clone(),
            pause_description: video.overview.clone(),
            ..self.clone()
        }
    }
}

/// `shouldStoreProgress`.
pub fn should_store_progress(position_ms: i64, duration_ms: i64) -> bool {
    !is_short_placeholder_duration(duration_ms) && position_ms >= PROGRESS_STORE_THRESHOLD_MS
}

/// `isProgressComplete`: `completion_fraction`, when known, is where the content really ends and
/// replaces the usual 90 %.
pub fn is_progress_complete(
    position_ms: i64,
    duration_ms: i64,
    ended: bool,
    completion_fraction: Option<f64>,
) -> bool {
    if is_short_placeholder_duration(duration_ms) {
        return false;
    }
    if ended {
        return true;
    }
    if duration_ms <= 0 {
        return false;
    }
    position_ms as f64 / duration_ms as f64 >= completion_fraction.unwrap_or(COMPLETION_THRESHOLD_FRACTION)
}

/// `isShortPlaceholderDuration`: 1 ms ..< 121 s; zero or negative takes the normal path.
pub fn is_short_placeholder_duration(duration_ms: i64) -> bool {
    (1..MIN_REAL_CONTENT_DURATION_MS).contains(&duration_ms)
}

/// The seek scrobble sequence of `scheduleProgressSyncAfterSeek`: `TrackingScrobbleCoordinator`
/// awaits the stop on every seek scrobbler before the restart is decided and sent.
pub async fn seek_scrobble<StopFut, Decide, StartFut>(stop: StopFut, decide: Decide)
where
    StopFut: std::future::Future<Output = ()>,
    Decide: FnOnce() -> Option<StartFut>,
    StartFut: std::future::Future<Output = ()>,
{
    stop.await;
    if let Some(start) = decide() {
        start.await;
    }
}

/// `isSeriesLikeWatchingContentType`.
pub fn is_series_like(kind: &str, include_anime: bool) -> bool {
    let kind = kind.trim();
    ["series", "tv", "show", "tvshow"]
        .iter()
        .any(|name| kind.eq_ignore_ascii_case(name))
        || (include_anime && kind.eq_ignore_ascii_case("anime"))
}

/// `buildPlaybackVideoId`.
pub fn build_playback_video_id(
    content_id: &str,
    season: Option<i32>,
    episode: Option<i32>,
    fallback_video_id: Option<&str>,
) -> String {
    match (season, episode) {
        (Some(season), Some(episode)) => format!("{content_id}:{season}:{episode}"),
        _ => fallback_video_id
            .filter(|id| !id.trim().is_empty())
            .unwrap_or(content_id)
            .to_owned(),
    }
}

/// `WatchingProgressRecord` as `toDomainProgressRecord` builds it.
struct DomainRecord {
    content_type: String,
    content_id: String,
    video_id: String,
    season: Option<i32>,
    episode: Option<i32>,
    last_updated: i64,
    last_position: i64,
    completed: bool,
    identity_key: String,
}

impl DomainRecord {
    fn of(entry: &WatchProgressEntry) -> Self {
        let entry = entry.normalized_completion();
        Self {
            identity_key: entry.resolved_progress_key(),
            completed: entry.is_effectively_completed(),
            content_type: entry.parent_meta_type,
            content_id: entry.parent_meta_id,
            video_id: entry.video_id,
            season: entry.season_number,
            episode: entry.episode_number,
            last_updated: entry.last_updated_epoch_ms,
            last_position: entry.last_position_ms,
        }
    }

    /// `matchesWatchingContent`: series-like types match by trimmed id, others exactly.
    fn matches(&self, kind: &str, id: &str) -> bool {
        if is_series_like(&self.content_type, false) && is_series_like(kind, false) {
            self.content_id.trim() == id.trim()
        } else {
            self.content_type == kind && self.content_id == id
        }
    }
}

/// `watchingProgressRecencyComparator`.
fn recency_cmp(a: &DomainRecord, b: &DomainRecord) -> Ordering {
    a.last_updated
        .cmp(&b.last_updated)
        .then(a.season.unwrap_or(0).cmp(&b.season.unwrap_or(0)))
        .then(a.episode.unwrap_or(0).cmp(&b.episode.unwrap_or(0)))
        .then(a.last_position.cmp(&b.last_position))
        .then(a.completed.cmp(&b.completed))
        .then_with(|| kotlin_cmp(&a.identity_key, &b.identity_key))
        .then_with(|| kotlin_cmp(&a.video_id, &b.video_id))
}

/// Kotlin's `maxWithOrNull`: the first of equal maxima wins.
fn max_by<'a, T>(items: impl IntoIterator<Item = &'a T>, cmp: impl Fn(&T, &T) -> Ordering) -> Option<&'a T>
where
    T: 'a,
{
    let mut best: Option<&T> = None;
    for item in items {
        if best.is_none_or(|current| cmp(item, current) == Ordering::Greater) {
            best = Some(item);
        }
    }
    best
}

/// `selectSeriesResumeForContinueWatching` with `preferFurthestEpisode` at its default (upstream
/// PR #3008: no caller passes the setting): the newest unfinished row with a season and episode
/// stays unless a completion at or after its position is newer than it; then, and without such a
/// row, the newest row of the series decides.
fn series_resume_index(records: &[DomainRecord]) -> usize {
    let newest = |candidates: &mut dyn Iterator<Item = usize>| {
        candidates.fold(None, |best: Option<usize>, index| match best {
            Some(best) if recency_cmp(&records[index], &records[best]) != Ordering::Greater => Some(best),
            _ => Some(index),
        })
    };
    let overall = newest(&mut (0..records.len())).unwrap_or(0);
    let Some(incomplete) = newest(&mut (0..records.len()).filter(|&index| {
        let record = &records[index];
        !record.completed && record.season.is_some() && record.episode.is_some()
    })) else {
        return overall;
    };
    let resume = &records[incomplete];
    let position = (resume.season.unwrap_or(0).max(0), resume.episode.unwrap_or(0));
    let stale = records.iter().any(|completed| {
        let (Some(season), Some(episode)) = (completed.season, completed.episode) else {
            return false;
        };
        completed.completed
            && (season.max(0), episode) >= position
            && completed.last_updated > resume.last_updated
    });
    if stale { overall } else { incomplete }
}

/// `continueWatchingProgressEntries`: movies as they are, one row per series
/// (`series_resume_index`), without completed rows, newest first.
fn continue_watching_records(records: Vec<DomainRecord>, limit: usize) -> Vec<DomainRecord> {
    let (series, others): (Vec<_>, Vec<_>) = records.into_iter().partition(|record| {
        is_series_like(&record.content_type, false) || (record.season.is_some() && record.episode.is_some())
    });
    let mut groups: Vec<(String, Vec<DomainRecord>)> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for record in series {
        let key = record.content_id.trim().to_owned();
        match index.get(&key) {
            Some(&position) => groups[position].1.push(record),
            None => {
                index.insert(key.clone(), groups.len());
                groups.push((key, vec![record]));
            }
        }
    }
    let mut latest = Vec::new();
    for (_, mut records) in groups {
        let best = series_resume_index(&records);
        latest.push(records.swap_remove(best));
    }
    let mut combined: Vec<DomainRecord> = others
        .into_iter()
        .chain(latest)
        .filter(|record| !record.completed)
        .collect();
    combined.sort_by_key(|record| std::cmp::Reverse(record.last_updated));
    combined.truncate(limit);
    combined
}

/// `continueWatchingEntries`: the in-progress rows Continue Watching shows, newest first.
pub fn continue_watching_entries(entries: &[WatchProgressEntry], limit: usize) -> Vec<WatchProgressEntry> {
    let selection: Vec<WatchProgressEntry> =
        newest_by_progress_key(entries.iter().filter(|entry| {
            entry.is_effectively_completed() || entry.is_in_progress_for_continue_watching()
        }))
        .into_values()
        .collect();
    let keys: HashSet<String> =
        continue_watching_records(selection.iter().map(DomainRecord::of).collect(), limit)
            .into_iter()
            .map(|record| record.identity_key)
            .collect();
    let mut result: Vec<WatchProgressEntry> = selection
        .into_iter()
        .filter(|entry| keys.contains(&entry.resolved_progress_key()))
        .filter(WatchProgressEntry::is_in_progress_for_continue_watching)
        .collect();
    result.sort_by_key(|entry| std::cmp::Reverse(entry.last_updated_epoch_ms));
    result
}

/// `resumeEntryForSeries`: the newest progress row of a title, unless it completed.
pub fn resume_entry_for_series(entries: &[WatchProgressEntry], meta_id: &str) -> Option<WatchProgressEntry> {
    let candidates: Vec<WatchProgressEntry> = newest_by_progress_key(entries.iter()).into_values().collect();
    let meta_id = meta_id.trim();
    if meta_id.is_empty() {
        return None;
    }
    let content: Vec<&WatchProgressEntry> = candidates
        .iter()
        .filter(|entry| entry.parent_meta_id.trim() == meta_id)
        .collect();
    let seed = content.first()?;
    let kind = if content
        .iter()
        .any(|entry| is_series_like(&entry.parent_meta_type, false))
    {
        "series".to_owned()
    } else {
        seed.parent_meta_type.clone()
    };
    let records: Vec<DomainRecord> = candidates.iter().map(DomainRecord::of).collect();
    let matching: Vec<&DomainRecord> = records
        .iter()
        .filter(|record| record.matches(&kind, meta_id))
        .collect();
    let best = max_by(matching, recency_cmp)?;
    if best.completed {
        return None;
    }
    candidates
        .iter()
        .find(|entry| entry.resolved_progress_key() == best.identity_key)
        .cloned()
}

/// `progressForVideo` over a profile's entries.
pub fn progress_for_video(
    entries: &[WatchProgressEntry],
    video_id: &str,
    parent_meta_id: Option<&str>,
    season: Option<i32>,
    episode: Option<i32>,
) -> Option<WatchProgressEntry> {
    resolve_progress_for_video(entries, video_id, parent_meta_id, season, episode)
}

/// `StreamResumeState`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamResumeState {
    pub position_ms: Option<i64>,
    pub progress_fraction: Option<f32>,
}

/// `resolveStreamResumeState`: stored progress wins over the launch's, an explicit percent
/// over a position; completed progress starts from the beginning.
pub fn resolve_stream_resume_state(
    progress: Option<&WatchProgressEntry>,
    initial_position_ms: Option<i64>,
    initial_progress_fraction: Option<f32>,
    start_from_beginning: bool,
) -> StreamResumeState {
    if start_from_beginning || progress.is_some_and(|entry| !entry.is_resumable()) {
        return StreamResumeState::default();
    }
    let fraction = match progress {
        Some(entry) => entry.progress_percent.map(|percent| percent / 100.0),
        None => initial_progress_fraction,
    }
    .filter(|fraction| *fraction > 0.0)
    .map(|fraction| fraction.clamp(0.0, 1.0));
    let position = if fraction.is_some() {
        None
    } else {
        progress
            .map(|entry| entry.last_position_ms)
            .or(initial_position_ms)
            .filter(|position| *position > 0)
    };
    StreamResumeState {
        position_ms: position,
        progress_fraction: fraction,
    }
}

/// `resolveEpisodeResume` (`PlayerScreenRuntimeSourceActions.kt:679-686`, also
/// `switchToDownloadedEpisode` `:520-530`): an episode the player switches to starts at its saved,
/// unfinished row, with both the position (`playerResumePositionMs`) and the percentage; the player
/// applies the position when there is one and the percentage otherwise.
pub fn resolve_episode_resume(progress: Option<&WatchProgressEntry>) -> StreamResumeState {
    let Some(entry) = progress.filter(|entry| !entry.is_completed) else {
        return StreamResumeState::default();
    };
    StreamResumeState {
        position_ms: Some(entry.player_resume_position_ms()).filter(|position| *position > 0),
        progress_fraction: entry
            .progress_percent
            .filter(|percent| *percent > 0.0)
            .map(|percent| (percent / 100.0).clamp(0.0, 1.0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::completion::reached_end;

    /// `isEpisodicType` (`EpisodicType.kt:3-13`), the gate of the series reconciliation after
    /// Continue Watching's "Mark as watched" (`WatchingActions.kt:195`).
    #[test]
    fn continue_watching_mark_watched_reconciles_episodic_types_with_anime() {
        for kind in ["series", "Show", " tv ", "TVSHOW", "anime"] {
            assert!(is_series_like(kind, true), "{kind}");
        }
        assert!(!is_series_like("anime", false));
        assert!(!is_series_like("movie", true));
    }

    /// `upsertPlaybackProgress` clears the next-up dismissals of any `series` playback row and
    /// of no other type (`WatchProgressRepository.kt:1413-1415`, audit CW-13).
    #[test]
    fn playback_of_a_series_row_clears_next_up_dismissals() {
        let mut row = WatchProgressEntry::new("series", "show", "Series", "show", "Show");
        assert!(!row.is_episode());
        assert!(row.clears_next_up_dismissals());
        // A completion without a duration (cleared instead of stored) clears them too.
        row.is_completed = true;
        assert!(row.clears_next_up_dismissals());
        for kind in ["anime", "tv", "movie"] {
            let mut episode = WatchProgressEntry::new(kind, "show", kind, "show:1:2", "Show");
            episode.season_number = Some(1);
            episode.episode_number = Some(2);
            assert!(!episode.clears_next_up_dismissals(), "{kind}");
        }
    }

    struct Spec<'a> {
        video_id: &'a str,
        parent: Option<&'a str>,
        season: Option<i32>,
        episode: Option<i32>,
        parent_type: Option<&'a str>,
        updated: i64,
        position: i64,
        duration: i64,
        completed: bool,
        percent: Option<f32>,
        source: &'a str,
        key: Option<&'a str>,
    }

    impl Default for Spec<'_> {
        fn default() -> Self {
            Self {
                video_id: "",
                parent: None,
                season: None,
                episode: None,
                parent_type: None,
                updated: 1,
                position: 120_000,
                duration: 1_000_000,
                completed: false,
                percent: None,
                source: SOURCE_LOCAL,
                key: None,
            }
        }
    }

    /// `WatchProgressRulesTest.entry`.
    fn entry(spec: Spec<'_>) -> WatchProgressEntry {
        let parent = spec
            .parent
            .unwrap_or_else(|| spec.video_id.split(':').next().unwrap_or(spec.video_id));
        let kind = spec
            .parent_type
            .unwrap_or(if spec.season.is_some() && spec.episode.is_some() {
                "series"
            } else {
                "movie"
            });
        WatchProgressEntry {
            season_number: spec.season,
            episode_number: spec.episode,
            last_position_ms: spec.position,
            duration_ms: spec.duration,
            last_updated_epoch_ms: spec.updated,
            is_completed: spec.completed,
            progress_percent: spec.percent,
            source: spec.source.into(),
            progress_key: spec.key.map(Into::into),
            ..WatchProgressEntry::new(kind, parent, kind, spec.video_id, "Title")
        }
    }

    fn ep(video_id: &str, episode: i32, updated: i64, completed: bool) -> WatchProgressEntry {
        entry(Spec {
            video_id,
            parent: Some("show"),
            season: Some(1),
            episode: Some(episode),
            updated,
            completed,
            ..Spec::default()
        })
    }

    #[test]
    fn save_threshold_starts_after_one_second() {
        assert!(!should_store_progress(999, 600_000));
        assert!(should_store_progress(1_000, 600_000));
        assert!(should_store_progress(1_000, 0));
    }

    #[test]
    fn short_error_clips_never_store_progress_or_count_as_completed() {
        for duration in [8_000_i64, 30_000, 120_999] {
            for position in [1_000, duration * 9 / 10, duration] {
                assert!(!should_store_progress(position, duration));
                assert!(!is_progress_complete(position, duration, false, None));
                assert!(!is_progress_complete(position, duration, true, None));
            }
            let clip = entry(Spec {
                video_id: "error",
                position: duration,
                duration,
                ..Spec::default()
            });
            assert!(!clip.normalized_completion().is_completed);
        }
    }

    #[test]
    fn content_at_the_minimum_duration_still_stores_and_completes_normally() {
        assert!(should_store_progress(1_000, 121_000));
        assert!(!is_progress_complete(108_899, 121_000, false, None));
        assert!(is_progress_complete(108_900, 121_000, false, None));
        assert!(is_progress_complete(121_000, 121_000, true, None));
    }

    #[tokio::test]
    async fn seek_scrobble_waits_for_the_stop_before_deciding_and_starting() {
        use std::sync::{Arc, Mutex};
        let events = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let stop_events = Arc::clone(&events);
        let stop = async move {
            tokio::task::yield_now().await;
            stop_events.lock().unwrap().push("stop-begin");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            stop_events.lock().unwrap().push("stop-end");
        };
        let decide_events = Arc::clone(&events);
        let start_events = Arc::clone(&events);
        seek_scrobble(stop, move || {
            decide_events.lock().unwrap().push("decide");
            Some(async move {
                start_events.lock().unwrap().push("start-end");
            })
        })
        .await;
        assert_eq!(
            *events.lock().unwrap(),
            vec!["stop-begin", "stop-end", "decide", "start-end"]
        );
    }

    #[test]
    fn a_playback_that_stopped_before_the_credits_is_not_a_finished_watch() {
        let mut row = WatchProgressEntry::new("series", "show", "series", "show:1:2", "Show");
        row.last_position_ms = 940_000;
        row.duration_ms = 1_000_000;
        assert!(row.is_effectively_completed());
        row.completion_fraction = Some(0.95);
        assert!(!row.is_effectively_completed());
        row.last_position_ms = 960_000;
        assert!(row.is_effectively_completed());
    }

    #[test]
    fn a_paused_provider_row_stays_a_resume_point_at_any_percentage() {
        let mut row = WatchProgressEntry::new("movie", "tt1", "movie", "tt1", "Movie");
        row.progress_percent = Some(96.0);
        assert!(row.is_effectively_completed());
        row.source = SOURCE_MDBLIST_PLAYBACK.into();
        assert!(!row.is_effectively_completed());
        assert!(row.is_resumable() && row.is_in_progress_for_continue_watching());
    }

    #[test]
    fn a_local_row_follows_the_higher_of_the_credits_and_the_source_threshold() {
        let session = WatchProgressPlaybackSession {
            content_type: "movie".into(),
            parent_meta_id: "tt1".into(),
            parent_meta_type: "movie".into(),
            video_id: "tt1".into(),
            title: "Movie".into(),
            ..WatchProgressPlaybackSession::default()
        };
        let entry = |position, ended, content_end_percent, source_threshold_percent| {
            session
                .entry_with(
                    position,
                    1_000_000,
                    ended,
                    1,
                    PlaybackCompletion {
                        content_end_percent,
                        source_threshold_percent,
                    },
                )
                .unwrap()
        };
        assert!(entry(920_000, false, None, None).is_completed);
        // The threshold is no higher than the app's own bar: the 90 % decides.
        assert!(entry(920_000, false, None, Some(80.0)).is_completed);
        let below = entry(920_000, false, None, Some(95.0));
        assert!(!below.is_completed && !below.is_effectively_completed());
        assert_eq!(below.completion_fraction, Some(0.95));
        assert!(!entry(930_000, false, Some(94.0), None).is_completed);
        assert!(entry(950_000, false, Some(94.0), None).is_completed);
        // Credits at 85 %: finished there, though the usual bar is at 90 %.
        assert!(entry(860_000, false, Some(85.0), Some(80.0)).is_completed);
        // REV-01: a stream that breaks at 35 % keeps that position and stays unwatched.
        let broken = entry(350_000, reached_end(350_000, 1_000_000, None), None, None);
        assert!(!broken.is_completed && !broken.is_effectively_completed());
        assert_eq!(broken.last_position_ms, 350_000);
        assert!(entry(999_000, reached_end(999_000, 1_000_000, None), None, None).is_completed);
        // An ended playback is over whatever the threshold says.
        assert!(entry(920_000, true, None, Some(100.0)).is_completed);
    }

    #[test]
    fn completion_detects_watched_threshold_and_ended_state() {
        assert!(is_progress_complete(920_000, 1_000_000, false, None));
        assert!(is_progress_complete(900_000, 1_000_000, false, None));
        assert!(!is_progress_complete(899_999, 1_000_000, false, None));
        assert!(is_progress_complete(1, 0, true, None));
        assert!(!is_progress_complete(200_000, 1_000_000, false, None));
    }

    #[test]
    fn resume_entry_for_series_picks_most_recent_episode() {
        let other = entry(Spec {
            video_id: "movie",
            updated: 30,
            ..Spec::default()
        });
        let result = resume_entry_for_series(
            &[ep("show:1:1", 1, 10, false), ep("show:1:2", 2, 20, false), other],
            "show",
        );
        assert_eq!(result.map(|entry| entry.video_id).as_deref(), Some("show:1:2"));
    }

    #[test]
    fn resume_entry_returns_null_when_no_series_entries_exist() {
        let movie = entry(Spec {
            video_id: "movie",
            ..Spec::default()
        });
        assert!(resume_entry_for_series(&[movie], "show").is_none());
    }

    #[test]
    fn continue_watching_entries_are_sorted_and_capped() {
        let names: Vec<String> = (1..=25).map(|index| format!("video-{index}")).collect();
        let entries: Vec<WatchProgressEntry> = names
            .iter()
            .enumerate()
            .map(|(index, name)| {
                entry(Spec {
                    video_id: name,
                    updated: index as i64 + 1,
                    ..Spec::default()
                })
            })
            .collect();
        let result = continue_watching_entries(&entries, CONTINUE_WATCHING_LIMIT);
        assert_eq!(result.len(), 20);
        assert_eq!(result.first().unwrap().video_id, "video-25");
        assert_eq!(result.last().unwrap().video_id, "video-6");
    }

    #[test]
    fn continue_watching_deduplicates_series_keeping_latest_episode_per_show() {
        let movie = entry(Spec {
            video_id: "movie-1",
            updated: 15,
            ..Spec::default()
        });
        let result = continue_watching_entries(
            &[ep("show:1:1", 1, 10, false), ep("show:1:2", 2, 20, false), movie],
            CONTINUE_WATCHING_LIMIT,
        );
        let ids: Vec<&str> = result.iter().map(|entry| entry.video_id.as_str()).collect();
        assert_eq!(ids, ["show:1:2", "movie-1"]);
    }

    #[test]
    fn continue_watching_excludes_explicit_100_percent_entries() {
        let complete = entry(Spec {
            video_id: "movie-complete",
            updated: 20,
            position: 0,
            duration: 0,
            percent: Some(100.0),
            ..Spec::default()
        });
        let in_progress = entry(Spec {
            video_id: "movie-progress",
            updated: 10,
            percent: Some(12.0),
            ..Spec::default()
        });
        let result = continue_watching_entries(&[complete, in_progress], CONTINUE_WATCHING_LIMIT);
        assert_eq!(
            result
                .iter()
                .map(|entry| entry.video_id.as_str())
                .collect::<Vec<_>>(),
            ["movie-progress"]
        );
    }

    #[test]
    fn continue_watching_drops_stale_resume_when_a_newer_episode_completed() {
        let result = continue_watching_entries(
            &[ep("show:1:4", 4, 10, false), ep("show:1:5", 5, 20, true)],
            CONTINUE_WATCHING_LIMIT,
        );
        assert!(result.is_empty());
        let kept = continue_watching_entries(
            &[ep("show:1:4", 4, 10, true), ep("show:1:5", 5, 20, false)],
            CONTINUE_WATCHING_LIMIT,
        );
        assert_eq!(
            kept.iter()
                .map(|entry| entry.video_id.as_str())
                .collect::<Vec<_>>(),
            ["show:1:5"]
        );
    }

    #[test]
    fn resume_entry_coalesces_series_type_variants_independent_of_order() {
        let mut stale = ep("show:1:4", 4, 10, false);
        stale.parent_meta_type = "SeRiEs".into();
        let mut completed = ep("show:1:5", 5, 20, true);
        completed.parent_meta_type = "TV".into();
        assert!(resume_entry_for_series(&[stale.clone(), completed.clone()], "show").is_none());
        assert!(resume_entry_for_series(&[completed, stale], "show").is_none());
    }

    #[test]
    fn resume_entry_ignores_a_movie_with_the_same_content_id() {
        let movie = entry(Spec {
            video_id: "shared-movie",
            parent: Some("shared"),
            parent_type: Some("movie"),
            updated: 30,
            ..Spec::default()
        });
        let series = entry(Spec {
            video_id: "shared:1:1",
            parent: Some("shared"),
            parent_type: Some("Show"),
            season: Some(1),
            episode: Some(1),
            updated: 20,
            ..Spec::default()
        });
        let key = series.resolved_progress_key();
        for list in [[movie.clone(), series.clone()], [series.clone(), movie.clone()]] {
            assert_eq!(
                resume_entry_for_series(&list, "shared").map(|entry| entry.resolved_progress_key()),
                Some(key.clone())
            );
        }
    }

    #[test]
    fn continue_watching_does_not_cross_map_aliases_that_share_a_video_id() {
        let active = entry(Spec {
            video_id: "shared-video",
            parent: Some("active-show"),
            season: Some(1),
            episode: Some(1),
            updated: 30,
            key: Some("active-show_s1e1"),
            ..Spec::default()
        });
        let stale = entry(Spec {
            video_id: "shared-video",
            parent: Some("completed-show"),
            season: Some(1),
            episode: Some(1),
            updated: 10,
            key: Some("completed-show_s1e1"),
            ..Spec::default()
        });
        let completed = entry(Spec {
            video_id: "completed-show:1:2",
            parent: Some("completed-show"),
            season: Some(1),
            episode: Some(2),
            updated: 20,
            completed: true,
            key: Some("completed-show_s1e2"),
            ..Spec::default()
        });
        let result = continue_watching_entries(&[stale, active, completed], CONTINUE_WATCHING_LIMIT);
        assert_eq!(
            result
                .iter()
                .map(WatchProgressEntry::resolved_progress_key)
                .collect::<Vec<_>>(),
            ["active-show_s1e1"]
        );
    }

    // Upstream PR #3008: watching or marking an earlier episode keeps the resume ahead of it.
    #[test]
    fn a_completion_behind_the_resume_keeps_it_in_continue_watching() {
        let resume = entry(Spec {
            video_id: "show:1:4",
            parent: Some("show"),
            season: Some(1),
            episode: Some(4),
            position: 15_000,
            duration: 1_200_000,
            updated: 100,
            ..Spec::default()
        });
        let videos = |entries: &[WatchProgressEntry]| {
            continue_watching_entries(entries, CONTINUE_WATCHING_LIMIT)
                .iter()
                .map(|entry| entry.video_id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            videos(&[resume.clone(), ep("show:1:2", 2, 200, true)]),
            ["show:1:4"]
        );
        // At or after its position and newer, the completion retires it.
        assert!(videos(&[resume.clone(), ep("show:1:4b", 4, 200, true)]).is_empty());
        assert!(videos(&[resume.clone(), ep("show:1:5", 5, 200, true)]).is_empty());
        // An older completion further on does not.
        assert_eq!(videos(&[resume, ep("show:1:5", 5, 50, true)]), ["show:1:4"]);
    }

    #[test]
    fn trakt_history_is_not_treated_as_active_resume() {
        let history = entry(Spec {
            video_id: "show:1:4",
            season: Some(1),
            episode: Some(4),
            position: 1,
            duration: 0,
            percent: Some(50.0),
            source: SOURCE_TRAKT_HISTORY,
            ..Spec::default()
        });
        assert!(!history.is_in_progress_for_continue_watching());
    }

    #[test]
    fn build_playback_video_id_uses_season_and_episode_when_present() {
        assert_eq!(
            build_playback_video_id("show", Some(1), Some(2), Some("fallback")),
            "show:1:2"
        );
        assert_eq!(
            build_playback_video_id("movie", None, None, Some("fallback")),
            "fallback"
        );
        assert_eq!(build_playback_video_id("movie", None, None, None), "movie");
    }

    #[test]
    fn playback_entries_store_completion_at_the_duration() {
        let session = WatchProgressPlaybackSession {
            profile_id: 1,
            content_type: "movie".into(),
            parent_meta_id: "tt1".into(),
            parent_meta_type: "movie".into(),
            video_id: "tt1".into(),
            title: "Film".into(),
            ..WatchProgressPlaybackSession::default()
        };
        assert!(session.entry_at(500, 6_000_000, false, 10).is_none());
        let partial = session.entry_at(60_000, 6_000_000, false, 10).unwrap();
        assert_eq!((partial.last_position_ms, partial.is_completed), (60_000, false));
        let done = session.entry_at(5_500_000, 6_000_000, false, 10).unwrap();
        assert_eq!((done.last_position_ms, done.is_completed), (6_000_000, true));
        let ended = session.entry_at(10, 0, true, 10).unwrap();
        assert_eq!((ended.is_completed, ended.progress_percent), (true, Some(100.0)));
    }

    #[test]
    fn stream_resume_prefers_stored_progress_and_skips_completed_rows() {
        let progress = entry(Spec {
            video_id: "movie",
            position: 90_000,
            ..Spec::default()
        });
        assert_eq!(
            resolve_stream_resume_state(Some(&progress), Some(5), None, false).position_ms,
            Some(90_000)
        );
        assert_eq!(
            resolve_stream_resume_state(Some(&progress), None, None, true),
            StreamResumeState::default()
        );
        let done = entry(Spec {
            video_id: "movie",
            completed: true,
            ..Spec::default()
        });
        assert_eq!(
            resolve_stream_resume_state(Some(&done), Some(5), None, false),
            StreamResumeState::default()
        );
        assert_eq!(
            resolve_stream_resume_state(None, Some(5), None, false).position_ms,
            Some(5)
        );
        let percent = entry(Spec {
            video_id: "movie",
            percent: Some(40.0),
            ..Spec::default()
        });
        let state = resolve_stream_resume_state(Some(&percent), None, None, false);
        assert_eq!((state.position_ms, state.progress_fraction), (None, Some(0.4)));
    }

    #[test]
    fn resume_position_uses_the_stored_position_or_percent() {
        let mut stored = entry(Spec {
            video_id: "movie",
            position: 300_000,
            ..Spec::default()
        });
        assert_eq!(stored.resolve_resume_position(200_000), 200_000);
        stored.duration_ms = 0;
        stored.last_position_ms = 0;
        stored.progress_percent = Some(50.0);
        assert_eq!(stored.resolve_resume_position(1_000_000), 500_000);
        assert_eq!(stored.resolve_resume_position(0), 0);
    }

    /// `isPercentOnlyResume` / `playerResumePositionMs`: only MDBList and Simkl rows with a
    /// percentage start without a position.
    #[test]
    fn percent_only_rows_resume_without_a_position() {
        let mut row = WatchProgressEntry {
            last_position_ms: 1_200_000,
            progress_percent: Some(40.0),
            tracking_provider_id: Some("mdblist".into()),
            ..WatchProgressEntry::new("series", "show", "series", "show:1:2", "Show")
        };
        assert!(row.is_percent_only_resume());
        assert_eq!(row.player_resume_position_ms(), 0);
        row.tracking_provider_id = Some("simkl".into());
        assert!(row.is_percent_only_resume());
        row.tracking_provider_id = Some("trakt".into());
        assert!(!row.is_percent_only_resume());
        assert_eq!(row.player_resume_position_ms(), 1_200_000);
        row.tracking_provider_id = Some("mdblist".into());
        row.progress_percent = None;
        assert!(!row.is_percent_only_resume());
        assert_eq!(row.player_resume_position_ms(), 1_200_000);
    }

    /// `resolveEpisodeResume` (`PlayerScreenRuntimeSourceActions.kt:679-686`): a finished row starts
    /// at 0; otherwise both the position and the percentage are handed to the player.
    #[test]
    fn episode_resume_keeps_position_and_percentage() {
        let mut row = WatchProgressEntry {
            last_position_ms: 2_400_000,
            duration_ms: 3_000_000,
            ..WatchProgressEntry::new("series", "show", "series", "show:1:5", "Show")
        };
        let resume = resolve_episode_resume(Some(&row));
        assert_eq!(
            (resume.position_ms, resume.progress_fraction),
            (Some(2_400_000), None)
        );
        row.progress_percent = Some(80.0);
        row.tracking_provider_id = Some("trakt".into());
        let resume = resolve_episode_resume(Some(&row));
        assert_eq!(
            (resume.position_ms, resume.progress_fraction),
            (Some(2_400_000), Some(0.8))
        );
        row.tracking_provider_id = Some("simkl".into());
        let resume = resolve_episode_resume(Some(&row));
        assert_eq!((resume.position_ms, resume.progress_fraction), (None, Some(0.8)));
        row.is_completed = true;
        assert_eq!(resolve_episode_resume(Some(&row)), StreamResumeState::default());
        assert_eq!(resolve_episode_resume(None), StreamResumeState::default());
    }

    /// `applyEpisodeStreamMetadata` over `playbackSession`: profile, title, artwork and ids carry
    /// over; the episode fields come from the new episode.
    #[test]
    fn episode_session_keeps_the_profile_and_title_artwork() {
        let current = WatchProgressPlaybackSession {
            profile_id: 3,
            content_type: "series".into(),
            parent_meta_id: "tt0000001".into(),
            parent_meta_type: "series".into(),
            video_id: "tt0000001:1:1".into(),
            title: "Show".into(),
            imdb_id: Some("tt0000001".into()),
            logo: Some("https://img.invalid/logo.png".into()),
            poster: Some("https://img.invalid/poster.jpg".into()),
            background: Some("https://img.invalid/bg.jpg".into()),
            season_number: Some(1),
            episode_number: Some(1),
            episode_title: Some("One".into()),
            episode_thumbnail: Some("https://img.invalid/e1.jpg".into()),
            pause_description: Some("First".into()),
            provider_name: Some("Source".into()),
            ..Default::default()
        };
        let video = nuvio_core::meta::MetaVideo {
            id: "tt0000001:1:2".into(),
            title: "Two".into(),
            season: Some(1),
            episode: Some(2),
            thumbnail: Some("https://img.invalid/e2.jpg".into()),
            overview: Some("Second".into()),
            ..Default::default()
        };
        let next = current.for_episode(&video.id, &video);
        assert_eq!(next.profile_id, 3);
        assert_eq!(next.imdb_id, current.imdb_id);
        assert_eq!(
            (&next.logo, &next.poster, &next.background),
            (&current.logo, &current.poster, &current.background)
        );
        assert_eq!(next.video_id, "tt0000001:1:2");
        assert_eq!((next.season_number, next.episode_number), (Some(1), Some(2)));
        assert_eq!(next.episode_title.as_deref(), Some("Two"));
        assert_eq!(
            next.episode_thumbnail.as_deref(),
            Some("https://img.invalid/e2.jpg")
        );
        assert_eq!(next.pause_description.as_deref(), Some("Second"));
        assert_eq!(next.provider_name, current.provider_name);
    }

    /// Audit PRG-02 / STR-07: an episode switched to in the player starts at its saved row, so the
    /// first local tick (it runs on the first playing poll, `player_host.rs` `last_persist_ms = 0`)
    /// keeps the saved position instead of replacing it with a ~1 s row.
    #[test]
    fn first_tick_after_an_episode_switch_keeps_the_saved_position() {
        let session = WatchProgressPlaybackSession {
            profile_id: 1,
            content_type: "series".into(),
            parent_meta_id: "tt0000001".into(),
            parent_meta_type: "series".into(),
            video_id: "tt0000001:1:5".into(),
            title: "Show".into(),
            season_number: Some(1),
            episode_number: Some(5),
            ..Default::default()
        };
        let duration = 50 * 60_000;
        let mut state = crate::state::WatchProgressState::default();
        let saved = session
            .entry_at(40 * 60_000, duration, false, 1_000)
            .expect("saved row");
        let saved = state.resolve_identity(saved);
        state.apply_playback(saved, false);

        let row =
            state.progress_for_video(&session.video_id, Some(&session.parent_meta_id), Some(1), Some(5));
        let start = resolve_episode_resume(row.as_ref()).position_ms.unwrap_or(0);
        assert_eq!(start, 40 * 60_000);
        let first_tick = session
            .entry_at(start + 1_500, duration, false, 2_000)
            .expect("first tick row");
        let first_tick = state.resolve_identity(first_tick);
        state.apply_playback(first_tick, false);
        let stored = state
            .progress_for_video(&session.video_id, Some(&session.parent_meta_id), Some(1), Some(5))
            .expect("episode row");
        assert!(
            stored.last_position_ms >= 40 * 60_000,
            "{}",
            stored.last_position_ms
        );
    }

    /// Audit PRG-05: a media-server stream URL (it carries the server's token) is not stored in the
    /// row (`PlayerScreenRuntimePlaybackActions.kt:105`); other sources keep it.
    #[test]
    fn server_stream_url_is_not_stored_in_the_row() {
        let session = WatchProgressPlaybackSession {
            content_type: "movie".into(),
            parent_meta_id: "tt0000002".into(),
            parent_meta_type: "movie".into(),
            video_id: "tt0000002".into(),
            title: "Movie".into(),
            provider_addon_id: Some("server:fake-server-id".into()),
            last_source_url: Some(
                "http://192.0.2.10:8096/Videos/x/stream?static=true&api_key=fake-token".into(),
            ),
            ..Default::default()
        };
        let row = session.entry_at(600_000, 3_000_000, false, 1_000).expect("row");
        assert_eq!(row.last_source_url, None);
        let addon = WatchProgressPlaybackSession {
            provider_addon_id: Some("com.example.addon".into()),
            last_source_url: Some("https://example.invalid/movie.mkv".into()),
            ..session
        };
        let row = addon.entry_at(600_000, 3_000_000, false, 1_000).expect("row");
        assert_eq!(
            row.last_source_url.as_deref(),
            Some("https://example.invalid/movie.mkv")
        );
    }
}
