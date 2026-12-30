//! `MdbListMutationTarget.kt`, `MdbListScrobbleReceipt.kt` and `MdbListHistoryPayload.kt` at
//! `upstream/Dev` @ `3bc13a527`: what a write targets in the snapshot, the scrobble body and
//! receipt, and the watched-history payload and receipt.

use super::http::{MdbListError, MdbListHttpResponse, http_date_epoch_ms};
use super::projection::to_mdblist_ids;
use super::sync::{
    MdbListItemType, MdbListMedia, MdbListMediaIndex, MdbListPlayback, MdbListSyncSnapshot,
    MdbListWatchedRecord, array_value, child_object, decode_ids, decode_media, instant_string, integer,
    normalize_media, number, object_value, response_element, text, timestamp,
};
use crate::tracking_media::{TrackingMediaKind, TrackingMediaReference, TrackingScrobbleAction};
use indexmap::IndexMap;
use serde_json::{Map, Value, json};

/// `MdbListMutationTarget`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdbListMutationTarget {
    pub kind: MdbListItemType,
    pub media: MdbListMedia,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub episode_title: Option<String>,
    pub episode_tmdb_id: Option<i64>,
    pub episode_tvdb_id: Option<i64>,
    pub scrobble_coordinates_resolved: bool,
}

impl MdbListMutationTarget {
    pub fn new(
        kind: MdbListItemType,
        media: MdbListMedia,
        season: Option<i32>,
        episode: Option<i32>,
    ) -> Self {
        Self {
            kind,
            media,
            season,
            episode,
            episode_title: None,
            episode_tmdb_id: None,
            episode_tvdb_id: None,
            scrobble_coordinates_resolved: true,
        }
    }

    pub fn key(&self) -> String {
        format!(
            "{}:{}:{}:{}",
            self.kind.name(),
            self.media.ids.key(),
            self.season.unwrap_or(-1),
            self.episode.unwrap_or(-1)
        )
    }

    /// `matches(MdbListWatchedRecord)`.
    pub fn matches_watched(&self, record: &MdbListWatchedRecord) -> bool {
        record.kind == self.kind
            && self.media.ids.matches(&record.media.ids)
            && (self.kind != MdbListItemType::Episode
                || (self.episode_tmdb_id.is_some() && self.episode_tmdb_id == record.episode_tmdb_id)
                || (self.episode_tvdb_id.is_some() && self.episode_tvdb_id == record.episode_tvdb_id)
                || (self.season == record.season && self.episode == record.episode))
    }

    /// `matches(MdbListPlayback)`.
    pub fn matches_playback(&self, record: &MdbListPlayback) -> bool {
        record.kind == self.kind
            && self.media.ids.matches(&record.media.ids)
            && self.season == record.season
            && self.episode == record.episode
    }

    /// `covers(MdbListPlayback)`: marking this target watched also ends `session`.
    pub fn covers(&self, session: &MdbListPlayback) -> bool {
        let same_media = || self.media.ids.matches(&session.media.ids);
        match self.kind {
            MdbListItemType::Show => {
                session.kind == MdbListItemType::Episode
                    && same_media()
                    && (self.season.is_none() || self.season == session.season)
            }
            MdbListItemType::Episode => {
                session.kind == MdbListItemType::Episode
                    && same_media()
                    && ((self.episode_tmdb_id.is_some() && self.episode_tmdb_id == session.episode_tmdb_id)
                        || (self.episode_tvdb_id.is_some()
                            && self.episode_tvdb_id == session.episode_tvdb_id)
                        || (self.season == session.season && self.episode == session.episode))
            }
            MdbListItemType::Movie | MdbListItemType::Season => self.matches_playback(session),
        }
    }

    /// `watched(at)`.
    pub fn watched(&self, at: &str) -> MdbListWatchedRecord {
        MdbListWatchedRecord {
            kind: self.kind,
            media: self.media.clone(),
            watched_at: at.to_string(),
            season: self.season,
            episode: self.episode,
            episode_title: self.episode_title.clone(),
            episode_tmdb_id: self.episode_tmdb_id,
            episode_tvdb_id: self.episode_tvdb_id,
        }
    }

    /// `scrobbleBody(progress)`: the progress is cut (not rounded) to two decimals.
    pub fn scrobble_body(&self, progress: Option<f64>) -> Value {
        let mut target = Map::new();
        target.insert("ids".into(), self.media.ids.request_ids());
        if self.kind == MdbListItemType::Episode {
            target.insert("season".into(), json!(self.season));
            target.insert("episode".into(), json!(self.episode));
        }
        let mut body = Map::new();
        let name = if self.kind == MdbListItemType::Movie {
            "movie"
        } else {
            "show"
        };
        body.insert(name.into(), Value::Object(target));
        if let Some(progress) = progress {
            let value = if progress < 0.01 {
                0.0
            } else {
                let decimal = format!("{progress:?}");
                let (whole, fraction) = decimal.split_once('.').unwrap_or((&decimal, "0"));
                let fraction: String = fraction.chars().take(2).collect();
                format!("{whole}.{fraction}").parse().unwrap_or(progress)
            };
            body.insert("progress".into(), json!(value));
        }
        Value::Object(body)
    }
}

/// `MdbListSyncSnapshot.mutationTarget`: the snapshot's known coordinates of `reference`.
pub fn mutation_target(
    snapshot: &MdbListSyncSnapshot,
    reference: &TrackingMediaReference,
) -> Option<MdbListMutationTarget> {
    let ids = to_mdblist_ids(&reference.ids)?;
    let is_movie = reference.kind == TrackingMediaKind::Movie
        || reference
            .catalog
            .as_ref()
            .is_some_and(|catalog| matches!(catalog.content_type.as_str(), "movie" | "film"));
    let kind = if is_movie {
        MdbListItemType::Movie
    } else if reference.episode.is_some() {
        MdbListItemType::Episode
    } else {
        MdbListItemType::Show
    };
    let index = MdbListMediaIndex::new(snapshot);
    let media = index.resolve(kind, &ids).merged(&MdbListMedia {
        ids: ids.clone(),
        title: reference.title.clone(),
        year: reference.year,
        poster: reference.poster_url.clone(),
        ..MdbListMedia::default()
    });
    let episode = reference.episode.as_ref().filter(|_| !is_movie);
    let known = episode.and_then(|episode| {
        snapshot.watched.iter().find(|record| {
            record.kind == MdbListItemType::Episode
                && record.media.ids.matches(&ids)
                && ((episode.tmdb_id.is_some() && episode.tmdb_id == record.episode_tmdb_id)
                    || (episode.tvdb_id.is_some() && episode.tvdb_id == record.episode_tvdb_id)
                    || (!episode.uses_tvdb_season_mapping
                        && episode.season == record.season
                        && Some(episode.number) == record.episode))
        })
    });
    let season = known
        .and_then(|known| known.season)
        .or(episode.and_then(|episode| episode.season));
    let number = known
        .and_then(|known| known.episode)
        .or(episode.map(|episode| episode.number));
    if kind == MdbListItemType::Episode
        && (!season.is_some_and(|season| season >= 0) || !number.is_some_and(|number| number >= 1))
    {
        return None;
    }
    Some(MdbListMutationTarget {
        kind,
        media,
        season,
        episode: number,
        episode_title: known
            .and_then(|known| known.episode_title.clone())
            .or_else(|| episode.and_then(|episode| episode.title.clone())),
        episode_tmdb_id: known
            .and_then(|known| known.episode_tmdb_id)
            .or(episode.and_then(|episode| episode.tmdb_id)),
        episode_tvdb_id: known
            .and_then(|known| known.episode_tvdb_id)
            .or(episode.and_then(|episode| episode.tvdb_id)),
        scrobble_coordinates_resolved: !episode.is_some_and(|episode| episode.uses_tvdb_season_mapping)
            || known.is_some(),
    })
}

/// `MdbListScrobbleReceipt`.
#[derive(Debug, Clone, PartialEq)]
pub struct MdbListScrobbleReceipt {
    pub target: MdbListMutationTarget,
    pub action: TrackingScrobbleAction,
    pub progress: f32,
    pub timestamp: String,
    pub playback_id: Option<i64>,
    /// `completionPercent`: the threshold the call carried.
    pub completion_percent: f32,
    /// `serverAction`: the action MDBList recorded.
    pub server_action: Option<String>,
}

impl MdbListScrobbleReceipt {
    /// The answer of MDBList decides; the percentage only when the answer does not say.
    pub fn is_watched(&self) -> bool {
        match self.server_action.as_deref() {
            Some("scrobble") => true,
            Some("pause" | "start" | "skip") => false,
            _ => self.action != TrackingScrobbleAction::Start && self.progress >= self.completion_percent,
        }
    }
}

/// `decodeMdbListScrobbleReceipt`.
pub fn decode_scrobble_receipt(
    response: &MdbListHttpResponse,
    target: &MdbListMutationTarget,
    action: TrackingScrobbleAction,
    now_epoch_ms: i64,
    completion_percent: f32,
) -> Result<MdbListScrobbleReceipt, MdbListError> {
    let element = response_element(&response.body)?;
    let body = object_value(&element)?;
    let accepted: &[&str] = if action == TrackingScrobbleAction::Start {
        &["start"]
    } else {
        &["pause", "stop", "scrobble", "skip"]
    };
    let server_action = text(body, &["action"])
        .filter(|value| accepted.contains(&value.as_str()))
        .ok_or(MdbListError::Decoding)?;
    let progress = text(body, &["progress"])
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|value| value.is_finite() && (0.0..=100.0).contains(value))
        .ok_or(MdbListError::Decoding)?;
    let episode = child_object(body, "episode")?;
    let parent = match child_object(
        body,
        if target.kind == MdbListItemType::Movie {
            "movie"
        } else {
            "show"
        },
    )? {
        Some(parent) => Some(parent),
        None => match episode {
            Some(episode) => child_object(episode, "show")?,
            None => None,
        },
    };
    let media = match parent {
        Some(parent) => {
            let decoded = decode_media(parent)?;
            if !decoded.ids.matches(&target.media.ids) {
                return Err(MdbListError::Decoding);
            }
            decoded.merged(&target.media)
        }
        None => target.media.clone(),
    };
    let episode_ids = match episode {
        Some(episode) => child_object(episode, "ids")?,
        None => None,
    };
    let resolved = MdbListMutationTarget {
        media,
        season: episode
            .and_then(|episode| integer(episode, &["season"]))
            .or(target.season),
        episode: episode
            .and_then(|episode| integer(episode, &["number", "episode"]))
            .or(target.episode),
        episode_title: episode
            .and_then(|episode| text(episode, &["title", "name"]))
            .or_else(|| target.episode_title.clone()),
        episode_tmdb_id: episode_ids
            .and_then(|ids| number(ids, &["tmdb", "tmdbid"]))
            .or(target.episode_tmdb_id),
        episode_tvdb_id: episode_ids
            .and_then(|ids| number(ids, &["tvdb", "tvdbid"]))
            .or(target.episode_tvdb_id),
        ..target.clone()
    };
    if resolved.kind == MdbListItemType::Episode
        && (!resolved.season.is_some_and(|season| season >= 0)
            || !resolved.episode.is_some_and(|episode| episode >= 1))
    {
        return Err(MdbListError::Decoding);
    }
    let timestamp = match timestamp(body, &["watched_at", "paused_at"])? {
        Some(value) => value,
        None => {
            let started = if action == TrackingScrobbleAction::Start {
                timestamp(body, &["started_at"])?
            } else {
                None
            };
            match started {
                Some(value) => value,
                None => response
                    .header("Date")
                    .and_then(http_date_epoch_ms)
                    .map(instant_string)
                    .unwrap_or_else(|| instant_string(now_epoch_ms)),
            }
        }
    };
    Ok(MdbListScrobbleReceipt {
        target: resolved,
        action,
        progress,
        timestamp,
        playback_id: number(body, &["id"]).filter(|id| *id > 0),
        completion_percent,
        server_action: Some(server_action),
    })
}

/// `MdbListSyncSnapshot.applyScrobble`.
pub fn apply_scrobble(
    snapshot: &MdbListSyncSnapshot,
    receipt: &MdbListScrobbleReceipt,
) -> Result<MdbListSyncSnapshot, MdbListError> {
    // MDBList ignored the call (the title was just marked watched).
    if receipt.server_action.as_deref() == Some("skip") {
        return Ok(snapshot.clone());
    }
    let target = &receipt.target;
    let remaining: Vec<MdbListPlayback> = snapshot
        .playback
        .iter()
        .filter(|session| !target.matches_playback(session))
        .cloned()
        .collect();
    if receipt.action == TrackingScrobbleAction::Start {
        return Ok(MdbListSyncSnapshot {
            playback: remaining,
            ..snapshot.clone()
        });
    }
    let watched = if receipt.is_watched() {
        let mut watched: Vec<MdbListWatchedRecord> = snapshot
            .watched
            .iter()
            .filter(|record| !target.matches_watched(record))
            .cloned()
            .collect();
        watched.push(target.watched(&receipt.timestamp));
        watched
    } else {
        snapshot.watched.clone()
    };
    let playback = if receipt.is_watched() {
        remaining
    } else {
        let mut playback = remaining;
        playback.push(MdbListPlayback {
            id: receipt.playback_id.or_else(|| {
                snapshot
                    .playback
                    .iter()
                    .find(|session| target.matches_playback(session))
                    .and_then(|session| session.id)
            }),
            kind: target.kind,
            media: target.media.clone(),
            progress: receipt.progress,
            updated_at: receipt.timestamp.clone(),
            season: target.season,
            episode: target.episode,
            episode_title: target.episode_title.clone(),
            episode_tmdb_id: target.episode_tmdb_id,
            episode_tvdb_id: target.episode_tvdb_id,
            runtime_minutes: None,
        });
        playback
    };
    normalize_media(MdbListSyncSnapshot {
        watched,
        playback,
        ..snapshot.clone()
    })
}

/// `MdbListHistoryChange`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdbListHistoryChange {
    pub target: MdbListMutationTarget,
    pub watched_at: Option<String>,
}

/// `mdbListHistoryPayload`: movies, episodes by their own ids, else shows with nested seasons.
pub fn history_payload(changes: &[MdbListHistoryChange]) -> String {
    let mut groups: IndexMap<&str, Vec<&MdbListHistoryChange>> = IndexMap::new();
    for change in changes {
        let target = &change.target;
        let group = if target.kind == MdbListItemType::Movie {
            "movies"
        } else if target.kind == MdbListItemType::Episode
            && (target.episode_tmdb_id.is_some() || target.episode_tvdb_id.is_some())
        {
            "episodes"
        } else {
            "shows"
        };
        groups.entry(group).or_default().push(change);
    }
    let mut payload = Map::new();
    for (group, items) in groups {
        let rows = items
            .into_iter()
            .map(|change| {
                let target = &change.target;
                let mut row = Map::new();
                let ids = if group == "episodes" {
                    let mut ids = Map::new();
                    if let Some(tmdb) = target.episode_tmdb_id {
                        ids.insert("tmdb".into(), json!(tmdb));
                    }
                    if let Some(tvdb) = target.episode_tvdb_id {
                        ids.insert("tvdb".into(), json!(tvdb));
                    }
                    Value::Object(ids)
                } else {
                    target.media.ids.request_ids()
                };
                row.insert("ids".into(), ids);
                if group == "shows" && target.kind == MdbListItemType::Episode {
                    let mut episode = Map::new();
                    episode.insert("number".into(), json!(target.episode));
                    if let Some(at) = &change.watched_at {
                        episode.insert("watched_at".into(), json!(at));
                    }
                    row.insert(
                        "seasons".into(),
                        json!([{ "number": target.season, "episodes": [Value::Object(episode)] }]),
                    );
                } else if let Some(at) = &change.watched_at {
                    row.insert("watched_at".into(), json!(at));
                }
                Value::Object(row)
            })
            .collect();
        payload.insert(group.into(), Value::Array(rows));
    }
    Value::Object(payload).to_string()
}

/// `MdbListHistoryReceipt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdbListHistoryReceipt {
    pub confirmed: Vec<MdbListWatchedRecord>,
    pub complete: bool,
    pub needs_snapshot: bool,
    pub not_found_count: usize,
}

/// `decodeMdbListHistoryReceipt`.
pub fn decode_history_receipt(
    body: &str,
    changes: &[MdbListHistoryChange],
    remove: bool,
) -> Result<MdbListHistoryReceipt, MdbListError> {
    let element = response_element(body)?;
    let payload = object_value(&element)?;
    let counts = match child_object(payload, if remove { "deleted" } else { "updated" })? {
        Some(counts) => counts,
        None if remove => child_object(payload, "removed")?.ok_or(MdbListError::Decoding)?,
        None => return Err(MdbListError::Decoding),
    };
    let mut failures = 0usize;
    if let Some(not_found) = child_object(payload, "not_found")? {
        for value in not_found.values() {
            failures += match value {
                Value::Array(items) => items.len(),
                other => {
                    let count: i64 = other.to_string().parse().map_err(|_| MdbListError::Decoding)?;
                    count.max(0) as usize
                }
            };
        }
    }
    let errors = array_value(payload, "errors")?.len();
    let mut requested: IndexMap<MdbListItemType, usize> = IndexMap::new();
    for change in changes {
        *requested.entry(change.target.kind).or_default() += 1;
    }
    let complete = failures == 0
        && errors == 0
        && requested.iter().all(|(kind, count)| {
            integer(counts, &[&format!("{}s", kind.lower())]).unwrap_or(0) >= *count as i32
        });
    let plays = if remove {
        Vec::new()
    } else {
        array_value(payload, "plays")?
            .iter()
            .map(|element| decode_play(object_value(element)?, changes))
            .collect::<Result<Vec<_>, _>>()?
    };
    let confirmed = if !plays.is_empty() {
        plays
    } else if complete && !remove {
        changes
            .iter()
            .filter(|change| change.target.kind != MdbListItemType::Show)
            .map(|change| {
                change
                    .watched_at
                    .as_deref()
                    .map(|at| change.target.watched(at))
                    .ok_or_else(|| MdbListError::Other("missing watched time".into()))
            })
            .collect::<Result<Vec<_>, _>>()?
    } else {
        Vec::new()
    };
    let has_expansion = changes
        .iter()
        .any(|change| change.target.kind == MdbListItemType::Show);
    Ok(MdbListHistoryReceipt {
        needs_snapshot: !complete || has_expansion || (confirmed.len() != changes.len() && !remove),
        not_found_count: if complete {
            0
        } else {
            failures
                .max(errors)
                .max(changes.len().saturating_sub(confirmed.len()))
                .max(1)
        },
        confirmed,
        complete,
    })
}

fn decode_play(
    row: &Map<String, Value>,
    changes: &[MdbListHistoryChange],
) -> Result<MdbListWatchedRecord, MdbListError> {
    let kind = match text(row, &["type"]).as_deref() {
        Some("movie") => MdbListItemType::Movie,
        Some("episode") => MdbListItemType::Episode,
        _ => return Err(MdbListError::Decoding),
    };
    let ids = if kind == MdbListItemType::Movie {
        decode_ids(row)?
    } else {
        decode_ids(child_object(row, "show")?.ok_or(MdbListError::Decoding)?)?
    };
    let (season, episode) = if kind == MdbListItemType::Episode {
        (
            Some(
                integer(row, &["season"])
                    .filter(|season| *season >= 0)
                    .ok_or(MdbListError::Decoding)?,
            ),
            Some(
                integer(row, &["number", "episode"])
                    .filter(|episode| *episode > 0)
                    .ok_or(MdbListError::Decoding)?,
            ),
        )
    } else {
        (None, None)
    };
    let row_ids = child_object(row, "ids")?;
    let is_episode = kind == MdbListItemType::Episode;
    let record = MdbListWatchedRecord {
        kind,
        media: MdbListMedia::of(ids.clone()),
        watched_at: timestamp(row, &["watched_at"])?.ok_or(MdbListError::Decoding)?,
        season,
        episode,
        episode_title: None,
        episode_tmdb_id: row_ids
            .and_then(|ids| number(ids, &["tmdb"]))
            .filter(|_| is_episode),
        episode_tvdb_id: row_ids
            .and_then(|ids| number(ids, &["tvdb"]))
            .filter(|_| is_episode),
    };
    let requested = changes
        .iter()
        .find(|change| change.target.matches_watched(&record))
        .or_else(|| {
            changes.iter().find(|change| {
                change.target.kind == MdbListItemType::Show && change.target.media.ids.matches(&ids)
            })
        })
        .map(|change| &change.target)
        .ok_or(MdbListError::Decoding)?;
    Ok(MdbListWatchedRecord {
        media: record.media.merged(&requested.media),
        episode_title: requested.episode_title.clone(),
        ..record
    })
}

#[cfg(test)]
mod tests {
    use super::super::sync::MdbListIds;
    use super::super::sync::test_support::*;
    use super::*;
    use crate::tracking_media::build_tracking_media_reference;

    fn episode_target() -> MdbListMutationTarget {
        let mut snapshot = MdbListSyncSnapshot::new(42);
        snapshot.watched = vec![movie(1)];
        mutation_target(
            &snapshot,
            &build_tracking_media_reference(
                "series",
                "tt1",
                Some("tt1:1:2"),
                Some("Show"),
                None,
                Some(1),
                Some(2),
                None,
            ),
        )
        .unwrap()
    }

    #[test]
    fn scrobble_body_cuts_progress_to_two_decimals() {
        let target = episode_target();
        let body = target.scrobble_body(Some(45.678));
        assert_eq!(body["show"]["ids"]["imdb"], "tt1");
        assert_eq!(body["show"]["season"], 1);
        assert_eq!(body["show"]["episode"], 2);
        assert_eq!(body["progress"], 45.67);
        assert_eq!(target.scrobble_body(Some(0.001))["progress"], 0.0);
        assert!(target.scrobble_body(None).get("progress").is_none());
    }

    #[test]
    fn movie_references_target_movies_and_episodes_need_coordinates() {
        let snapshot = MdbListSyncSnapshot::new(42);
        let movie = mutation_target(
            &snapshot,
            &build_tracking_media_reference(
                "movie",
                "tmdb:5",
                None,
                Some("Film"),
                Some("2020"),
                None,
                None,
                None,
            ),
        )
        .unwrap();
        assert_eq!(movie.kind, MdbListItemType::Movie);
        assert_eq!(movie.media.ids.tmdb, Some(5));
        assert_eq!(movie.media.year, Some(2020));
        assert!(
            mutation_target(
                &snapshot,
                &build_tracking_media_reference(
                    "series",
                    "kitsu:5",
                    None,
                    None,
                    None,
                    Some(1),
                    Some(1),
                    None
                )
            )
            .is_none()
        );
    }

    #[test]
    fn stop_receipt_over_completion_moves_playback_to_history() {
        let target = episode_target();
        let response = MdbListHttpResponse::new(
            200,
            r#"{"action":"scrobble","progress":95,"watched_at":"2026-09-07T00:00:00Z","id":9}"#,
        );
        let receipt =
            decode_scrobble_receipt(&response, &target, TrackingScrobbleAction::Stop, 0, 80.0).unwrap();
        assert!(receipt.is_watched());

        let mut snapshot = MdbListSyncSnapshot::new(42);
        snapshot.playback = vec![MdbListPlayback {
            kind: MdbListItemType::Episode,
            season: Some(1),
            episode: Some(2),
            ..playback(40.0, TEST_TIME)
        }];
        let next = apply_scrobble(&snapshot, &receipt).unwrap();
        assert!(next.playback.is_empty());
        assert_eq!(next.watched.len(), 1);
        assert_eq!(next.watched[0].watched_at, "2026-09-07T00:00:00Z");
    }

    #[test]
    fn pause_receipt_keeps_partial_playback_and_rejects_other_titles() {
        let target = episode_target();
        let response = MdbListHttpResponse::new(
            200,
            r#"{"action":"pause","progress":40,"paused_at":"2026-09-07T00:00:00Z"}"#,
        );
        let receipt =
            decode_scrobble_receipt(&response, &target, TrackingScrobbleAction::Pause, 0, 80.0).unwrap();
        let next = apply_scrobble(&MdbListSyncSnapshot::new(42), &receipt).unwrap();
        assert_eq!(next.playback.len(), 1);
        assert_eq!(next.playback[0].progress, 40.0);

        let other = MdbListHttpResponse::new(
            200,
            r#"{"action":"pause","progress":40,"show":{"ids":{"imdb":"tt99"}}}"#,
        );
        assert_eq!(
            decode_scrobble_receipt(&other, &target, TrackingScrobbleAction::Pause, 0, 80.0).unwrap_err(),
            MdbListError::Decoding
        );
        let start = MdbListHttpResponse::new(200, r#"{"action":"pause","progress":40}"#);
        assert!(decode_scrobble_receipt(&start, &target, TrackingScrobbleAction::Start, 0, 80.0).is_err());
    }

    #[test]
    fn the_answer_of_mdblist_decides_whether_the_playback_was_watched() {
        let target = episode_target();
        let receipt = |action: &str, progress: i32, requested| {
            let response = MdbListHttpResponse::new(
                200,
                format!(r#"{{"action":"{action}","progress":{progress},"paused_at":"{TEST_TIME}"}}"#),
            );
            decode_scrobble_receipt(&response, &target, requested, 0, 90.0).unwrap()
        };
        assert!(!receipt("pause", 92, TrackingScrobbleAction::Stop).is_watched());
        assert!(!receipt("pause", 92, TrackingScrobbleAction::Pause).is_watched());
        assert!(receipt("scrobble", 85, TrackingScrobbleAction::Stop).is_watched());
        assert!(receipt("stop", 92, TrackingScrobbleAction::Stop).is_watched());
        assert!(!receipt("stop", 85, TrackingScrobbleAction::Stop).is_watched());
    }

    #[test]
    fn a_stop_mdblist_skips_leaves_the_snapshot_as_it_was() {
        let response = MdbListHttpResponse::new(
            200,
            r#"{"action":"skip","progress":40.0,"message":"ignored","watched_at":"2026-09-06T01:00:00Z"}"#,
        );
        let receipt = decode_scrobble_receipt(
            &response,
            &episode_target(),
            TrackingScrobbleAction::Stop,
            0,
            80.0,
        )
        .unwrap();
        assert!(!receipt.is_watched());
        let mut snapshot = MdbListSyncSnapshot::new(42);
        snapshot.playback = vec![playback(40.0, TEST_TIME)];
        assert_eq!(apply_scrobble(&snapshot, &receipt).unwrap(), snapshot);
    }

    #[test]
    fn history_payload_groups_movies_episode_ids_and_nested_show_episodes() {
        let movie_target = MdbListMutationTarget::new(
            MdbListItemType::Movie,
            MdbListMedia::of(MdbListIds {
                tmdb: Some(5),
                ..MdbListIds::default()
            }),
            None,
            None,
        );
        let mut episode_by_id = episode_target();
        episode_by_id.episode_tmdb_id = Some(500);
        let payload: Value = serde_json::from_str(&history_payload(&[
            MdbListHistoryChange {
                target: movie_target,
                watched_at: Some(TEST_TIME.into()),
            },
            MdbListHistoryChange {
                target: episode_by_id,
                watched_at: None,
            },
            MdbListHistoryChange {
                target: episode_target(),
                watched_at: Some(TEST_TIME.into()),
            },
        ]))
        .unwrap();
        assert_eq!(payload["movies"][0]["ids"]["tmdb"], 5);
        assert_eq!(payload["movies"][0]["watched_at"], TEST_TIME);
        assert_eq!(payload["episodes"][0]["ids"]["tmdb"], 500);
        assert_eq!(payload["shows"][0]["seasons"][0]["number"], 1);
        assert_eq!(payload["shows"][0]["seasons"][0]["episodes"][0]["number"], 2);
    }

    #[test]
    fn history_receipt_confirms_complete_adds_and_counts_missing_items() {
        let change = MdbListHistoryChange {
            target: episode_target(),
            watched_at: Some(TEST_TIME.into()),
        };
        let complete = decode_history_receipt(
            r#"{"updated":{"episodes":1}}"#,
            std::slice::from_ref(&change),
            false,
        )
        .unwrap();
        assert!(complete.complete);
        assert_eq!(complete.confirmed.len(), 1);
        assert!(!complete.needs_snapshot);

        let missing = decode_history_receipt(
            r#"{"updated":{"episodes":0},"not_found":{"episodes":[{}]}}"#,
            std::slice::from_ref(&change),
            false,
        )
        .unwrap();
        assert!(!missing.complete);
        assert_eq!(missing.not_found_count, 1);
        assert!(missing.needs_snapshot);

        let removed = decode_history_receipt(r#"{"removed":{"episodes":1}}"#, &[change], true).unwrap();
        assert!(removed.complete);
        assert!(removed.confirmed.is_empty());
    }
}
