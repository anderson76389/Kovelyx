//! Native Home rows derived from the active profile; cache never grants playback authorization.
use super::{Data, Result, err};
use nuvio_core::meta::{MetaDetails, MetaVideo};
use nuvio_storage::profile_setting_key;
use nuvio_trackers::{
    ContinueWatchingItem,
    preferences::{self, ClickAction, ContinueWatchingPreferences, SectionStyle, SortMode},
    progress::is_series_like,
    tracking::{self, TrackingProviderId, WatchProgressSource},
};
use std::time::Duration;

#[derive(Default)]
pub(crate) struct Rows {
    pub(crate) prefs: ContinueWatchingPreferences,
    pub(crate) poster: nuvio_core::PosterCardStyle,
    pub(crate) items: Vec<ContinueWatchingItem>,
    pub(crate) upcoming: Vec<ContinueWatchingItem>,
}

impl Rows {
    /// Whether a card is still one of the rows, so that its menu can act on it.
    pub(crate) fn has(&self, item: &ContinueWatchingItem) -> bool {
        let mut rows = self.items.iter().chain(&self.upcoming);
        rows.any(|row| same_item(row, item))
    }
    /// When the next of the episodes shown airs, which changes its card.
    pub(crate) fn next_release(&self, now: i64) -> Option<i64> {
        self.items
            .iter()
            .chain(&self.upcoming)
            .filter_map(|item| {
                nuvio_core::release_date::parse_episode_release_epoch_ms_in(
                    item.released.as_deref(),
                    &nuvio_core::release_date::SystemZone,
                )
            })
            .filter(|at| *at > now)
            .min()
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Setting {
    Visible(bool),
    Style(SectionStyle),
    Thumbnails(bool),
    Spoilers(bool),
    Unaired(bool),
    Premieres(bool),
    Furthest(bool),
    Sort(SortMode),
    Click(ClickAction),
    ResumePrompt(bool),
}

impl Data {
    pub(crate) fn continue_preferences(&self) -> Result<ContinueWatchingPreferences> {
        let raw = self
            .db
            .get_setting(&profile_setting_key(preferences::STORAGE_KEY, self.profile))
            .map_err(err)?;
        Ok(ContinueWatchingPreferences::from_payload(raw.as_deref()))
    }

    pub(crate) fn set_continue_preference(&self, setting: Setting) -> Result<ContinueWatchingPreferences> {
        let key = profile_setting_key(preferences::STORAGE_KEY, self.profile);
        let raw = self.db.get_setting(&key).map_err(err)?;
        let mut values = raw
            .as_deref()
            .map(serde_json::from_str::<serde_json::Map<String, serde_json::Value>>)
            .transpose()
            .map_err(|_| "The saved Continue Watching preferences could not be read.")?
            .unwrap_or_default();
        let (field, value) = match setting {
            Setting::Visible(v) => ("isVisible", serde_json::json!(v)),
            Setting::Style(v) => ("style", serde_json::json!(v)),
            Setting::Thumbnails(v) => ("use_episode_thumbnails_in_cw", serde_json::json!(v)),
            Setting::Spoilers(v) => ("blur_continue_watching_next_up", serde_json::json!(v)),
            Setting::Unaired(v) => ("show_unaired_next_up", serde_json::json!(v)),
            Setting::Premieres(v) => ("show_premieres_in_cw", serde_json::json!(v)),
            Setting::Furthest(v) => ("upNextFromFurthestEpisode", serde_json::json!(v)),
            Setting::Sort(v) => ("sort_mode", serde_json::json!(v)),
            Setting::Click(v) => ("click_action", serde_json::json!(v)),
            Setting::ResumePrompt(v) => ("showResumePromptOnLaunch", serde_json::json!(v)),
        };
        values.insert(field.to_owned(), value);
        let raw = serde_json::Value::Object(values).to_string();
        self.db.set_setting(&key, &raw).map_err(err)?;
        Ok(ContinueWatchingPreferences::from_payload(Some(&raw)))
    }

    /// Where progress is kept: the chosen tracking service while it is connected, else this profile.
    pub(crate) fn watch_progress_source(&self) -> Result<WatchProgressSource> {
        let read = |key: &str| {
            self.db
                .get_setting(&profile_setting_key(key, self.profile))
                .map_err(err)
        };
        let raw = match read(tracking::TRAKT_SETTINGS_STORAGE_KEY)? {
            Some(raw) => Some(raw),
            None => read("tracking_settings")?,
        };
        // Without saved settings it is the release's own choice, as for the services themselves.
        let requested = tracking::TrackingSettings::decode(raw.as_deref()).watch_progress_source;
        let connected = self.saved_tracking_status()?;
        Ok(tracking::effective_watch_progress_source(
            requested,
            |provider| match provider {
                TrackingProviderId::Trakt => connected.trakt,
                TrackingProviderId::Simkl => connected.simkl,
                TrackingProviderId::MdbList => connected.mdblist,
            },
        ))
    }

    /// Whether the app picks the source of a title nobody has watched yet.
    pub(crate) fn chooses_sources(&self) -> bool {
        self.auto_play(&MetaDetails::default(), "").is_some()
    }

    /// The rows of the source that keeps this profile's progress. What they miss is looked up, and
    /// `Event::Changed` says when to read them again. `refresh` asks again for series that had no
    /// next episode.
    pub(crate) fn continue_watching(&self, refresh: bool) -> Result<Rows> {
        self.show_watched_posters(&self.shown_history()?);
        let prefs = self.continue_preferences()?;
        if !prefs.is_visible {
            return Ok(Rows {
                prefs,
                ..Rows::default()
            });
        }
        let style = self
            .db
            .get_setting(&profile_setting_key("poster_card_style", self.profile))
            .map_err(err)?;
        let rows = self.tracking().continue_watching(refresh);
        Ok(Rows {
            poster: nuvio_core::PosterCardStyle::decode(style.as_deref()),
            prefs,
            items: rows.items,
            upcoming: rows.upcoming,
        })
    }

    /// The title of a card and the video that goes on. A download needs no connection, so what the
    /// card knows is enough for one (`launchPlaybackWithDownloadPreference`).
    pub(crate) async fn continue_title(&self, item: &ContinueWatchingItem) -> Result<(MetaDetails, String)> {
        let title = self.meta(&item.parent_meta_type, &item.parent_meta_id);
        let known = as_known(item);
        let found = if self.downloaded(&known, &item.video_id).is_some() {
            let title = tokio::time::timeout(Duration::from_secs(3), title).await;
            let title = title.ok().and_then(Result::ok);
            let whole = title.and_then(|title| Some((target(&title, item).ok()?, title)));
            whole.unwrap_or_else(|| (item.video_id.clone(), known))
        } else {
            let title = title.await?;
            (target(&title, item)?, title)
        };
        Ok((found.1, found.0))
    }

    pub(crate) async fn mark_continue_watched(&self, item: &ContinueWatchingItem) -> Result<Rows> {
        let tracking = self.tracking();
        tracking
            .mark_card_watched(&item.parent_meta_id, &item.video_id)
            .await?;
        self.continue_watching(false)
    }

    /// The whole title goes, or another episode in progress would take its place.
    pub(crate) async fn remove_continue_item(&self, item: &ContinueWatchingItem) -> Result<Rows> {
        let tracking = self.tracking();
        tracking
            .remove_card(
                &item.parent_meta_id,
                item.is_next_up,
                (item.next_up_seed_season_number, item.next_up_seed_episode_number),
            )
            .await?;
        self.continue_watching(false)
    }
}

pub(crate) fn same_item(a: &ContinueWatchingItem, b: &ContinueWatchingItem) -> bool {
    a.parent_meta_id == b.parent_meta_id
        && a.parent_meta_type == b.parent_meta_type
        && a.video_id == b.video_id
        && a.season_number == b.season_number
        && a.episode_number == b.episode_number
        && a.is_next_up == b.is_next_up
}

/// The title of a card as the card knows it.
fn as_known(item: &ContinueWatchingItem) -> MetaDetails {
    let episode = item.season_number.is_some() || item.episode_number.is_some();
    MetaDetails {
        id: item.parent_meta_id.clone(),
        kind: item.parent_meta_type.clone(),
        name: item.title.clone(),
        poster: item.poster.clone(),
        logo: item.logo.clone(),
        background: item.background.clone(),
        videos: episode
            .then(|| MetaVideo {
                id: item.video_id.clone(),
                title: item.episode_title.clone().unwrap_or_default(),
                season: item.season_number,
                episode: item.episode_number,
                thumbnail: item.episode_thumbnail.clone(),
                ..MetaVideo::default()
            })
            .into_iter()
            .collect(),
        ..MetaDetails::default()
    }
}

/// Prefer the stored ID, then match the exact season and episode when a current addon replaced
/// its episode IDs. Never fall through to a different or first episode.
pub(crate) fn target(meta: &MetaDetails, item: &ContinueWatchingItem) -> Result<String> {
    if !is_series_like(&item.parent_meta_type, true) {
        return Ok(if item.video_id.trim().is_empty() {
            meta.id.clone()
        } else {
            item.video_id.clone()
        });
    }
    meta.videos
        .iter()
        .find(|e| {
            !item.video_id.trim().is_empty()
                && e.id == item.video_id
                && item.season_number.is_none_or(|s| e.season == Some(s))
                && item.episode_number.is_none_or(|n| e.episode == Some(n))
        })
        .or_else(|| {
            let (season, number) = (item.season_number?, item.episode_number?);
            let mut matching = meta
                .videos
                .iter()
                .filter(|e| e.season == Some(season) && e.episode == Some(number) && !e.id.trim().is_empty());
            let found = matching.next()?;
            matching.next().is_none().then_some(found)
        })
        .map(|v| v.id.clone())
        .ok_or_else(|| "The exact saved episode is not available from this source.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::now;
    use futures::executor::block_on;
    use nuvio_trackers::WatchedState;
    use nuvio_trackers::{WatchProgressEntry, WatchProgressState};
    use std::sync::Arc;

    #[test]
    fn interrupted_launch_is_one_shot_scoped_and_respects_profile_preference() {
        use crate::services::resume_launch::Marker;
        use nuvio_trackers::WatchProgressPlaybackSession;
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let local = Data::new(db.clone(), 1, 1).unwrap();
        let other = Data::new(db.clone(), 2, 1).unwrap();
        let mut row = WatchProgressEntry::new("movie", "fixture-title", "movie", "fixture-video", "Fixture");
        row.last_position_ms = 25_000;
        row.duration_ms = 120_000;
        row.last_updated_epoch_ms = now();
        for profile in [1, 2] {
            db.update_watch_progress(profile, |_| {
                let mut state = WatchProgressState::default();
                state.apply_external_progress(vec![row.clone()]);
                (Some(state.encode()), ())
            })
            .unwrap();
        }
        let session = WatchProgressPlaybackSession {
            profile_id: 1,
            parent_meta_type: "movie".into(),
            parent_meta_id: "fixture-title".into(),
            video_id: "fixture-video".into(),
            poster: Some("https://fixture.invalid/private-poster.png".into()),
            provider_name: Some("Synthetic non-identity".into()),
            ..Default::default()
        };
        assert!(local.consume_interrupted_playback().unwrap().is_none());
        let marker_key = profile_setting_key("gpui_resume_launch", 1);
        assert!(db.get_setting(&marker_key).unwrap().is_none());
        let older = Marker::from_session(&session).unwrap();
        let current = Marker::from_session(&session).unwrap();
        assert!(local.mark_interrupted_playback(&older).unwrap());
        assert!(local.mark_interrupted_playback(&current).unwrap());
        let serialized = db
            .get_setting(&profile_setting_key("gpui_resume_launch", 1))
            .unwrap()
            .unwrap();
        let marker: serde_json::Value = serde_json::from_str(&serialized).unwrap();
        assert_eq!(
            marker.as_object().unwrap().keys().map(String::as_str).collect::<std::collections::BTreeSet<_>>(),
            std::collections::BTreeSet::from(["profile", "token", "kind", "parent", "video", "season", "episode"])
        );
        assert!(!serialized.contains("private-poster"));
        assert!(!serialized.contains("Synthetic non-identity"));
        local.clear_interrupted_playback(&older).unwrap();
        assert!(other.consume_interrupted_playback().unwrap().is_none());
        assert!(other.mark_interrupted_playback(&current).is_err());
        local.set_continue_preference(Setting::ResumePrompt(false)).unwrap();
        assert!(local.consume_interrupted_playback().unwrap().is_none());
        local.set_continue_preference(Setting::ResumePrompt(true)).unwrap();
        assert_eq!(
            local.consume_interrupted_playback().unwrap().unwrap().item.video_id,
            "fixture-video"
        );
        assert!(local.consume_interrupted_playback().unwrap().is_none());
        assert!(db.get_setting(&marker_key).unwrap().is_none());
        local.mark_interrupted_playback(&current).unwrap();
        local.clear_interrupted_playback(&current).unwrap();
        assert!(local.consume_interrupted_playback().unwrap().is_none());
        assert_eq!(other.progress().unwrap().entries().len(), 1);
    }

    #[test]
    fn confirmed_continue_removal_drops_the_whole_title_of_this_profile_only() {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let local = Data::new(db.clone(), 1, 1).unwrap();
        let other = Data::new(db.clone(), 2, 2).unwrap();
        let make = |episode: i32| {
            let video = format!("fixture-series:1:{episode}");
            let mut item = WatchProgressEntry::new("series", "fixture-series", "series", &video, "Fixture");
            item.last_position_ms = 25_000;
            item.duration_ms = 120_000;
            item.last_updated_epoch_ms = now();
            item.season_number = Some(1);
            item.episode_number = Some(episode);
            item
        };
        let one = make(1);
        let two = make(2);
        for profile in [1, 2] {
            db.update_watch_progress(profile, |_| {
                let mut state = WatchProgressState::default();
                state.apply_external_progress(vec![one.clone(), two.clone()]);
                (Some(state.encode()), ())
            })
            .unwrap();
        }
        let card = local
            .continue_watching(false)
            .unwrap()
            .items
            .into_iter()
            .next()
            .unwrap();
        let has = |data: &Data| data.continue_watching(false).unwrap().has(&card);
        assert!(has(&local));
        assert_eq!(local.progress().unwrap().entries().len(), 2);
        block_on(local.remove_continue_item(&card)).unwrap();
        assert!(local.progress().unwrap().entries().is_empty());
        assert_eq!(other.progress().unwrap().entries().len(), 2);
        assert!(!has(&local) && has(&other));
    }

    #[test]
    fn continue_mark_watched_preserves_episode_identity_and_profile_scope() {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let local = Data::new(db.clone(), 1, 1).unwrap();
        let other = Data::new(db.clone(), 2, 2).unwrap();
        let make = |episode: i32| {
            let video = format!("fixture-series:1:{episode}");
            let mut item = WatchProgressEntry::new("series", "fixture-series", "series", &video, "Fixture");
            item.last_position_ms = 25_000;
            item.duration_ms = 120_000;
            item.last_updated_epoch_ms = now();
            item.season_number = Some(1);
            item.episode_number = Some(episode);
            item.episode_title = Some(format!("Fixture episode {episode}"));
            item.background = Some("https://fixture.invalid/poster.png".into());
            item
        };
        let one = make(1);
        let two = make(2);
        for profile in [1, 2] {
            db.update_watch_progress(profile, |_| {
                let mut state = WatchProgressState::default();
                state.apply_external_progress(vec![one.clone(), two.clone()]);
                (Some(state.encode()), ())
            })
            .unwrap();
        }
        let card = local
            .continue_watching(false)
            .unwrap()
            .items
            .into_iter()
            .next()
            .unwrap();
        let has = |data: &Data| data.continue_watching(false).unwrap().has(&card);
        assert!(has(&local));
        assert_eq!(local.progress().unwrap().entries().len(), 2);
        block_on(local.mark_continue_watched(&card)).unwrap();
        let episode = card.episode_number.unwrap();
        let sibling = if episode == 1 { 2 } else { 1 };
        let marks = WatchedState::decode(db.watched_payload(1).unwrap().as_deref());
        assert!(marks.is_watched("fixture-series", "series", Some(1), Some(episode)));
        assert!(!marks.is_watched("fixture-series", "series", Some(1), Some(sibling)));
        assert!(
            WatchedState::decode(db.watched_payload(2).unwrap().as_deref())
                .items()
                .is_empty()
        );
        let items = marks.items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, format!("Fixture episode {episode}"));
        assert_eq!(items[0].video_id.as_deref(), Some(card.video_id.as_str()));
        assert_eq!(
            items[0].poster.as_deref(),
            Some("https://fixture.invalid/poster.png")
        );
        let remaining = local.progress().unwrap().entries();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].episode_number, Some(sibling));
        assert_eq!(other.progress().unwrap().entries().len(), 2);
    }

    #[test]
    fn exact_episode_prevents_wrong_season_and_ambiguous_fallback() {
        let series = WatchProgressEntry::new("series", "tt1", "series", "reused-id", "Series");
        let mut item = series.to_continue_watching_item();
        item.season_number = Some(2);
        item.episode_number = Some(1);
        let mut meta = MetaDetails {
            kind: "series".into(),
            id: "tt1".into(),
            videos: vec![
                MetaVideo {
                    id: "reused-id".into(),
                    season: Some(1),
                    episode: Some(1),
                    ..Default::default()
                },
                MetaVideo {
                    id: "new-id".into(),
                    season: Some(2),
                    episode: Some(1),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(target(&meta, &item).unwrap(), "new-id");
        let mut duplicate = meta.videos[1].clone();
        duplicate.id = "another".into();
        meta.videos.push(duplicate);
        assert!(target(&meta, &item).is_err());
    }

    #[test]
    fn the_style_belongs_to_the_profile_and_other_fields_stay() {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let a = Data::new(db.clone(), 1, 1).unwrap();
        let b = Data::new(db.clone(), 2, 1).unwrap();
        let key = profile_setting_key(preferences::STORAGE_KEY, 1);
        db.set_setting(
            &key,
            r#"{"dismissedNextUpKeys":["tt-dismissed"],"future":{"retain":true}}"#,
        )
        .unwrap();
        let pref = a
            .set_continue_preference(Setting::Style(SectionStyle::Poster))
            .unwrap();
        assert_eq!(pref.style, SectionStyle::Poster);
        assert!(pref.is_dismissed("tt-dismissed"));
        assert_eq!(b.continue_preferences().unwrap().style, SectionStyle::Card);
        assert!(db.get_setting(&key).unwrap().unwrap().contains("retain"));
    }

    #[test]
    fn the_rows_know_when_their_next_episode_airs() {
        let card = |released: &str| {
            let mut item = WatchProgressEntry::new("series", "tt1", "series", "tt1:1:2", "Fixture")
                .to_continue_watching_item();
            item.released = Some(released.into());
            item
        };
        let rows = Rows {
            items: vec![card("2020-01-01T10:00:00Z"), card("2020-01-03T10:00:00Z")],
            upcoming: vec![card("2020-01-02T10:00:00Z")],
            ..Default::default()
        };
        assert_eq!(rows.next_release(1_577_880_000_000), Some(1_577_959_200_000));
        assert_eq!(rows.next_release(1_700_000_000_000), None);
    }
}
