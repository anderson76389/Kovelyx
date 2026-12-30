//! Interrupted internal-player identity, stored atomically in the existing scoped settings table.
//! No URLs, headers, provider credentials or artwork are part of the marker.
use super::{Data, Result, err, now};
use nuvio_storage::profile_setting_key;
use nuvio_trackers::{
    ContinueWatchingItem, WatchProgressEntry, WatchProgressPlaybackSession, WatchedState,
    next_up::{NextUpCache, seeds},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Marker {
    profile: i32,
    token: String,
    kind: String,
    parent: String,
    video: String,
    season: Option<i32>,
    episode: Option<i32>,
}

fn valid_id(id: &str) -> bool {
    // Metadata identities (IMDb, Stremio episode IDs, provider namespaces) only.
    // Do not preserve arbitrary URL/path-shaped, escaped, whitespace or userinfo text.
    let bytes = id.as_bytes();
    !id.is_empty()
        && id.len() <= 512
        && !id.starts_with(['.', '~'])
        && !matches!(
            id.rsplit('.')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str(),
            "mp4"
                | "mkv"
                | "avi"
                | "mov"
                | "m4v"
                | "webm"
                | "ts"
                | "mpeg"
                | "mpg"
                | "m3u8"
                | "mpd"
                | "flv"
                | "wmv"
                | "srt"
                | "ass"
                | "torrent"
                | "nzb"
        )
        && !(bytes.get(1) == Some(&b':') && bytes[0].is_ascii_alphabetic())
        && !matches!(
            id.split(':')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str(),
            "http" | "https" | "file" | "ftp" | "smb" | "rtsp" | "rtmp" | "magnet" | "data" | "nntp"
        )
        && id
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ':' | '.' | '_' | '-' | '+' | '|' | '~'))
}
impl Marker {
    pub(crate) fn from_session(session: &WatchProgressPlaybackSession) -> Option<Self> {
        let marker = Self {
            profile: session.profile_id,
            token: uuid::Uuid::new_v4().simple().to_string(),
            kind: session.parent_meta_type.clone(),
            parent: session.parent_meta_id.clone(),
            video: session.video_id.clone(),
            season: session.season_number,
            episode: session.episode_number,
        };
        marker.valid().then_some(marker)
    }
    fn valid(&self) -> bool {
        self.profile > 0
            && self.token.len() == 32
            && self.token.bytes().all(|b| b.is_ascii_hexdigit())
            && self.kind.len() <= 64
            && valid_id(&self.kind)
            && valid_id(&self.parent)
            && valid_id(&self.video)
            && self.season.is_some() == self.episode.is_some()
    }
    fn owns(&self, profile: i32) -> bool {
        self.profile == profile && self.valid()
    }
    fn matches(&self, row: &WatchProgressEntry) -> bool {
        row.parent_meta_type == self.kind
            && row.parent_meta_id == self.parent
            && row.video_id == self.video
            && row.season_number == self.season
            && row.episode_number == self.episode
    }
    fn eligible_next(&self, item: &ContinueWatchingItem) -> bool {
        item.is_next_up
            && item.parent_meta_type == self.kind
            && item.parent_meta_id == self.parent
            && valid_id(&item.video_id)
            && item.video_id != self.video
            && item
                .season_number
                .zip(item.episode_number)
                .zip(self.season.zip(self.episode))
                .is_some_and(|(next, prior)| next > prior)
    }
}

pub(crate) struct Candidate {
    owner: std::sync::Weak<nuvio_storage::Database>,
    marker: Marker,
    pub(crate) item: ContinueWatchingItem,
}

impl Data {
    pub(crate) fn mark_interrupted_playback(&self, marker: &Marker) -> Result<bool> {
        if !marker.owns(self.profile) {
            return Err("Playback profile changed.".into());
        }
        // The reference's marker without saved progress cannot offer a prompt.
        // Delay persistence until the identity is already present in this exact
        // profile's ordinary progress state; never retain an arbitrary launch value.
        let entries = self.progress()?.entries();
        let mut owned = entries.iter().filter(|row| marker.matches(row));
        if owned.next().is_none() || owned.next().is_some() {
            return Ok(false);
        }
        let value = serde_json::to_value(marker).map_err(err)?;
        self.db
            .update_native_resume_launch_payload(self.profile, |raw| {
                *raw = value;
                Ok(true)
            })
            .map_err(err)
    }
    pub(crate) fn clear_interrupted_playback(&self, marker: &Marker) -> Result<()> {
        if !marker.owns(self.profile) {
            return Err("Playback profile changed.".into());
        }
        let value = serde_json::to_value(marker).map_err(err)?;
        // An older writer cannot clear the marker of a newer accepted playback.
        self.db
            .update_native_resume_launch_payload(self.profile, |raw| {
                if *raw == value {
                    *raw = Value::Null;
                }
                Ok(())
            })
            .map_err(err)
    }
    pub(crate) fn consume_interrupted_playback(&self) -> Result<Option<Candidate>> {
        let prefs = self.continue_preferences()?;
        if !prefs.show_resume_prompt_on_launch {
            // Like the reference, disabling the prompt does not erase playback progress or consume its marker.
            return Ok(None);
        }
        let raw = self
            .db
            .update_native_resume_launch_payload(self.profile, |value| Ok(std::mem::take(value)))
            .map_err(err)?;
        let Ok(marker) = serde_json::from_value::<Marker>(raw) else {
            return Ok(None);
        };
        let item = self.resolve_resume_candidate(&marker, prefs.up_next_from_furthest_episode)?;
        Ok(item.map(|item| Candidate {
            owner: std::sync::Arc::downgrade(&self.db),
            marker,
            item,
        }))
    }

    /// The one-shot marker was already consumed. The visible card may be stale:
    /// on explicit selection, re-read only the current profile's ordinary owned
    /// progress/cache and keep the exact displayed playback target or refuse.
    pub(crate) fn revalidate_resume_candidate(
        &self,
        candidate: &Candidate,
    ) -> Result<Option<ContinueWatchingItem>> {
        if !candidate
            .owner
            .upgrade()
            .is_some_and(|db| std::sync::Arc::ptr_eq(&db, &self.db))
        {
            return Ok(None);
        }
        let prefs = self.continue_preferences()?;
        if !prefs.show_resume_prompt_on_launch {
            return Ok(None);
        }
        Ok(self
            .resolve_resume_candidate(&candidate.marker, prefs.up_next_from_furthest_episode)?
            .filter(|item| {
                let shown = &candidate.item;
                item.parent_meta_type == shown.parent_meta_type
                    && item.parent_meta_id == shown.parent_meta_id
                    && item.video_id == shown.video_id
                    && item.season_number == shown.season_number
                    && item.episode_number == shown.episode_number
                    && item.is_next_up == shown.is_next_up
            }))
    }

    fn resolve_resume_candidate(
        &self,
        marker: &Marker,
        prefer_furthest: bool,
    ) -> Result<Option<ContinueWatchingItem>> {
        if !marker.owns(self.profile) {
            return Ok(None);
        }
        let entries = self.progress()?.entries();
        let mut matches = entries.iter().filter(|row| marker.matches(row));
        let Some(row) = matches.next() else {
            return Ok(None);
        };
        if matches.next().is_some() {
            return Ok(None);
        }
        if row.is_resumable() {
            return Ok(Some(row.to_continue_watching_item()));
        }
        if !row.is_episode() {
            return Ok(None);
        }
        // Completed episodes can use only a released, exact-seed, already saved local Next Up card.
        // Do not fetch metadata, use another provider's cache, or invent an episode at launch.
        let watched =
            WatchedState::decode(self.db.watched_payload(self.profile).map_err(err)?.as_deref()).items();
        let candidates = seeds(&entries, &watched, prefer_furthest);
        let Some(seed) = candidates.into_iter().find(|seed| {
            seed.id == marker.parent
                && seed.kind == marker.kind
                && Some(seed.season) == marker.season
                && Some(seed.episode) == marker.episode
        }) else {
            return Ok(None);
        };
        let raw = self
            .db
            .get_setting(&profile_setting_key(
                "cw_enrichment_cache_nuvio_sync",
                self.profile,
            ))
            .map_err(err)?;
        let cache: NextUpCache = raw
            .as_deref()
            .filter(|r| r.len() <= 16 * 1024 * 1024)
            .and_then(|r| serde_json::from_str(r).ok())
            .unwrap_or_default();
        let mut next = cache
            .restore(&[seed], now(), false, true, |_| false)
            .into_iter()
            .map(|(_, item)| item)
            .filter(|item| marker.eligible_next(item));
        let item = next.next();
        Ok(item.filter(|_| next.next().is_none()))
    }
}
