//! Watch progress rows as the cloud exchanges them (`ProgressSyncAdapter`).
//!
//! The local model and its rules live in `nuvio-trackers`; these are the plain records the
//! sync RPCs read and write, so `nuvio-sync` needs nothing beyond `nuvio-core`.

/// `ProgressSyncRecord`: a row of `sync_pull_watch_progress` (and of a push).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProgressSyncRecord {
    pub content_id: String,
    pub content_type: String,
    pub video_id: String,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub position: i64,
    pub duration: i64,
    pub last_watched: i64,
    pub progress_key: String,
}

/// `ProgressDeltaEvent`: a row of `sync_pull_watch_progress_delta`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProgressDeltaEvent {
    pub event_id: i64,
    pub operation: String,
    pub progress_key: String,
    pub content_id: String,
    pub content_type: String,
    pub video_id: String,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub position: i64,
    pub duration: i64,
    pub last_watched: i64,
}

/// `buildWatchProgressKey`: `<content>_s<season>e<episode>` for episodes, the content id
/// otherwise.
pub fn build_watch_progress_key(content_id: &str, season: Option<i32>, episode: Option<i32>) -> String {
    match (season, episode) {
        (Some(season), Some(episode)) => format!("{content_id}_s{season}e{episode}"),
        _ => content_id.to_owned(),
    }
}

impl ProgressSyncRecord {
    /// `ProgressSyncRecord.resolvedProgressKey`.
    pub fn resolved_progress_key(&self) -> String {
        if self.progress_key.trim().is_empty() {
            build_watch_progress_key(&self.content_id, self.season, self.episode)
        } else {
            self.progress_key.clone()
        }
    }
}

impl ProgressDeltaEvent {
    /// `ProgressDeltaEvent.resolvedProgressKey`.
    pub fn resolved_progress_key(&self) -> String {
        if self.progress_key.trim().is_empty() {
            build_watch_progress_key(&self.content_id, self.season, self.episode)
        } else {
            self.progress_key.clone()
        }
    }

    /// `ProgressDeltaEvent.toProgressSyncRecord`.
    pub fn to_record(&self) -> ProgressSyncRecord {
        ProgressSyncRecord {
            content_id: self.content_id.clone(),
            content_type: self.content_type.clone(),
            video_id: self.video_id.clone(),
            season: self.season,
            episode: self.episode,
            position: self.position,
            duration: self.duration,
            last_watched: self.last_watched,
            progress_key: self.progress_key.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_follow_the_episode_shape() {
        assert_eq!(build_watch_progress_key("show", Some(1), Some(2)), "show_s1e2");
        assert_eq!(build_watch_progress_key("movie", None, None), "movie");
        assert_eq!(build_watch_progress_key("show", Some(1), None), "show");
    }

    #[test]
    fn key_only_delta_delete_preserves_its_opaque_identity() {
        let event = ProgressDeltaEvent {
            event_id: 7,
            operation: "delete".into(),
            progress_key: "  Remote/Delete-Key  ".into(),
            ..ProgressDeltaEvent::default()
        };
        assert_eq!(event.resolved_progress_key(), "  Remote/Delete-Key  ");
        assert_eq!(event.video_id, "");
    }
}
