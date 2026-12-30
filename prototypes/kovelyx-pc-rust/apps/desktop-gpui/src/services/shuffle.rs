//! Random episodes of a series (`EpisodeShuffleRepository`). The choice of what to shuffle is saved
//! in the profile, on this computer; the rules are in `nuvio_trackers::shuffle`. What was picked is
//! kept with the tracking, where Continue Watching finds the same episode.
use super::{Data, MetaDetails, Result, now};
use nuvio_core::meta::MetaVideo;
use nuvio_trackers::{
    WatchProgressEntry, WatchedState,
    primary_action::SeriesPrimaryAction,
    shuffle::{
        EpisodeShuffleSettings, RandomEpisodePicker, ShuffleSurface, shuffle_episode_progress,
        shuffle_primary_action, watched_shuffle_episodes,
    },
};
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};

/// When a title's page was opened last. A new visit picks again.
pub(crate) type Visit = Arc<AtomicI64>;

/// What the sheet offers for one series.
pub(crate) struct Offer {
    picker: RandomEpisodePicker,
    resumable: Vec<(i32, i32)>,
    pub(crate) all: usize,
    pub(crate) unwatched: usize,
}

/// An episode the sheet shows before it plays.
#[derive(Clone)]
pub(crate) struct Pick {
    pub(crate) video: MetaVideo,
    pub(crate) watched: bool,
    pub(crate) resumes: bool,
}

fn started(entry: &WatchProgressEntry) -> bool {
    !entry.is_effectively_completed() && (entry.last_position_ms > 0 || entry.progress_fraction() > 0.)
}

fn place(video: &MetaVideo) -> (i32, i32) {
    (video.season.unwrap_or(0), video.episode.unwrap_or(0))
}

impl Offer {
    pub(crate) fn pick(&mut self, include_watched: bool) -> Option<Pick> {
        let video = self.picker.pick(include_watched, None, true)?;
        Some(Pick {
            watched: self.picker.is_watched(&video),
            resumes: self.resumable.contains(&place(&video)),
            video,
        })
    }
}

impl Data {
    /// Whether series offer to be shuffled at all.
    pub(crate) fn offers_shuffle(&self) -> bool {
        self.tracking().shuffles().available
    }
    /// `shuffleSetAvailable`. What was chosen for each series stays.
    pub(crate) fn offer_shuffle(&self, available: bool) -> Result<bool> {
        self.tracking().offer_shuffles(available);
        Ok(self.offers_shuffle())
    }

    /// How the episodes of this title are shuffled, or `None` where that is not offered.
    pub(crate) fn shuffle_settings(&self, m: &MetaDetails) -> Option<EpisodeShuffleSettings> {
        let profile = self.tracking().shuffles();
        let kind = m.kind.to_lowercase();
        if !profile.available || !matches!(kind.as_str(), "series" | "tv" | "show" | "tvshow") {
            return None;
        }
        let settings = profile.settings(&m.id, &m.kind);
        let episodes = m
            .videos
            .iter()
            .any(|v| v.season.unwrap_or(0) > 0 && v.episode.unwrap_or(0) > 0);
        (settings.enabled || episodes).then_some(settings)
    }

    /// `shuffleSave`.
    pub(crate) fn save_shuffle(&self, id: &str, settings: EpisodeShuffleSettings) -> Result<()> {
        if id.trim().is_empty() {
            return Err("This series cannot be shuffled.".into());
        }
        if self.tracking().save_shuffle(id, settings) {
            Ok(())
        } else {
            Err("The choice could not be saved.".into())
        }
    }

    /// The title's page was opened, which picks another episode for its play button.
    pub(crate) fn visit_title(&self) {
        self.title_visit.store(now(), Ordering::Relaxed);
    }

    /// What the play button does while the series is shuffled.
    pub(super) fn shuffled_action(
        &self,
        m: &MetaDetails,
        settings: EpisodeShuffleSettings,
        entries: &[WatchProgressEntry],
        seen: &WatchedState,
    ) -> Option<SeriesPrimaryAction> {
        let visit = self.title_visit.load(Ordering::Relaxed);
        let watched = |v: &MetaVideo| seen.is_watched(&m.id, &m.kind, v.season, v.episode);
        self.tracking().with_shuffled(|picks| {
            shuffle_primary_action(m, self.profile, settings, entries, watched, visit, picks)
        })
    }

    /// The episode after this one while the series is shuffled, or `None` in it once there is no
    /// other. A series that is not shuffled has no answer.
    pub(crate) fn shuffled_next(&self, m: &MetaDetails, video: &str) -> Option<Option<String>> {
        let settings = self.shuffle_settings(m)?;
        if !settings.enabled {
            let surface = ShuffleSurface::Playback;
            self.tracking()
                .with_shuffled(|picks| picks.clear_selection(self.profile, &m.id, surface));
            return None;
        }
        let current = m.videos.iter().find(|episode| episode.id == video)?;
        let seen = self.shown_history().ok()?;
        let watched = watched_shuffle_episodes(&m.videos, |v| {
            seen.is_watched(&m.id, &m.kind, v.season, v.episode)
        });
        let progress = shuffle_episode_progress(&m.id, &self.shown_progress().ok()?);
        let next = self.tracking().with_shuffled(|picks| {
            picks.select(
                self.profile,
                &m.id,
                &m.videos,
                settings.include_watched,
                &watched,
                &progress,
                ShuffleSurface::Playback,
                current.season.zip(current.episode),
                0,
                None,
            )
        });
        Some(next.map(|episode| episode.id))
    }

    /// The episodes the sheet can pick from.
    pub(crate) fn shuffle_offer(&self, m: &MetaDetails) -> Result<Offer> {
        let entries = self.shown_progress()?;
        let seen = self.shown_history()?;
        let watched = watched_shuffle_episodes(&m.videos, |v| {
            seen.is_watched(&m.id, &m.kind, v.season, v.episode)
        });
        let progress = shuffle_episode_progress(&m.id, &entries);
        let resumable = progress
            .iter()
            .filter(|(_, entry)| started(entry))
            .map(|(place, _)| *place)
            .collect();
        let picker = RandomEpisodePicker::new(
            &m.id,
            m.videos.clone(),
            watched,
            progress,
            uuid::Uuid::new_v4().as_u64_pair().0,
            now(),
        );
        Ok(Offer {
            all: picker.count(true),
            unwatched: picker.count(false),
            resumable,
            picker,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const STORAGE: &str = "episode_shuffle";
    fn series() -> MetaDetails {
        let video = |episode: i32| MetaVideo {
            id: format!("tt1:1:{episode}"),
            title: format!("Episode {episode}"),
            season: Some(1),
            episode: Some(episode),
            released: Some("2020-01-01".into()),
            available: true,
            ..Default::default()
        };
        MetaDetails {
            id: "tt1".into(),
            kind: "series".into(),
            name: "Fixture".into(),
            videos: (1..=4).map(video).collect(),
            ..Default::default()
        }
    }

    fn data() -> Data {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        Data::new(db, 1, 1).unwrap()
    }

    #[test]
    fn it_is_offered_only_where_the_profile_and_the_title_have_it() {
        let data = data();
        assert_eq!(data.shuffle_settings(&series()), None);
        data.put_preference(STORAGE, Some(r#"{"available":true}"#))
            .unwrap();
        let off = data.shuffle_settings(&series()).unwrap();
        assert!(!off.enabled && !off.include_watched);
        let mut film = series();
        film.kind = "movie".into();
        assert_eq!(data.shuffle_settings(&film), None);
        let on = EpisodeShuffleSettings {
            enabled: true,
            include_watched: false,
        };
        data.save_shuffle("tt1", on).unwrap();
        assert_eq!(data.shuffle_settings(&series()), Some(on));
    }

    #[test]
    fn a_shuffled_series_plays_a_random_episode_and_keeps_it_for_the_visit() {
        // Every test in the process shares the picks.
        let mut series = series();
        series.id = "tt2".into();
        let data = data();
        data.put_preference(STORAGE, Some(r#"{"available":true}"#))
            .unwrap();
        let on = EpisodeShuffleSettings {
            enabled: true,
            include_watched: false,
        };
        data.save_shuffle("tt2", on).unwrap();
        data.visit_title();
        let first = data.details_state(&series).unwrap();
        let action = first.series_action.clone().unwrap();
        assert!(first.shuffle.unwrap().enabled);
        assert_eq!(
            data.details_state(&series)
                .unwrap()
                .series_action
                .unwrap()
                .video_id,
            action.video_id
        );
        let mut offer = data.shuffle_offer(&series).unwrap();
        assert_eq!((offer.all, offer.unwatched), (4, 4));
        let picks: std::collections::HashSet<_> =
            (0..4).map(|_| offer.pick(true).unwrap().video.id).collect();
        assert_eq!(picks.len(), 4);
        // Playback goes on with another one, and says so again when asked twice.
        let next = data.shuffled_next(&series, "tt1:1:2").unwrap().unwrap();
        assert_ne!(next, "tt1:1:2");
        assert_eq!(data.shuffled_next(&series, "tt1:1:2").unwrap().unwrap(), next);
        let off = EpisodeShuffleSettings {
            enabled: false,
            ..on
        };
        data.save_shuffle("tt2", off).unwrap();
        assert_eq!(data.shuffled_next(&series, "tt1:1:2"), None);
    }
}
