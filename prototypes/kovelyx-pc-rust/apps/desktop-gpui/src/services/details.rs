//! Local title/episode actions use the same normalized watched/progress payloads as the shipping client.
use super::*;
use nuvio_core::meta::MetaVideo;
use nuvio_gpui_tracking::EpisodeScope as Toggled;
use nuvio_trackers::{
    primary_action::{SeriesPrimaryAction, series_primary_action},
    progress::is_series_like,
    series::episode_playback_id,
};
#[derive(Clone, Default)]
pub(crate) struct DetailsState {
    pub episode_progress: std::collections::HashMap<String, f32>,
    pub season_text_mode: bool,
    pub watched: bool,
    pub watched_episodes: std::collections::HashSet<String>,
    /// The ones a running rewatch has covered.
    pub rewatched_episodes: std::collections::HashSet<String>,
    /// The title is being watched again, on Simkl.
    pub rewatching: bool,
    pub target: Option<String>,
    /// The episode the play button opens and whether it resumes, follows or starts there.
    pub series_action: Option<SeriesPrimaryAction>,
    pub movie_resume: bool,
    /// How its episodes are shuffled; `None` where that is not offered.
    pub shuffle: Option<nuvio_trackers::shuffle::EpisodeShuffleSettings>,
    /// The service that keeps the user's ratings, and the rating of this title there.
    pub own_rating: Option<(nuvio_trackers::tracking::TrackingProviderId, Option<f64>)>,
}
impl Data {
    pub(crate) fn details_state(&self, m: &MetaDetails) -> Result<DetailsState> {
        let seen = self.shown_history()?;
        self.show_watched_posters(&seen);
        let entries = self.shown_progress()?;
        let title = self.tracking().title_watched(m);
        let mut watched_episodes = std::collections::HashSet::new();
        let mut rewatched_episodes = std::collections::HashSet::new();
        let mut episode_progress = std::collections::HashMap::new();
        for (video, episode) in m.videos.iter().zip(&title.episodes) {
            if episode.watched {
                watched_episodes.insert(video.id.clone());
            }
            if episode.rewatched {
                rewatched_episodes.insert(video.id.clone());
            }
            if let Some(fraction) = episode.progress_fraction.filter(|part| part.is_finite()) {
                episode_progress.insert(video.id.clone(), fraction);
            }
        }
        let season_text_mode = self
            .db
            .get_setting(&nuvio_storage::profile_setting_key(
                "season_view_mode",
                self.profile,
            ))
            .map_err(err)?
            .as_deref()
            .is_some_and(|value| value.eq_ignore_ascii_case("text"));
        let series = is_series_like(&m.kind, true)
            || m.videos.iter().any(|v| v.season.is_some() || v.episode.is_some());
        let shuffle = self.shuffle_settings(m);
        let shuffled = shuffle.filter(|settings| settings.enabled);
        let series_action = if let Some(settings) = shuffled {
            self.shuffled_action(m, settings, &entries, &seen)
        } else if series {
            series_primary_action(
                m,
                &entries,
                &seen.items(),
                |v| seen.is_watched(&m.id, &m.kind, v.season, v.episode),
                &nuvio_core::release_date::today_iso_date(),
                now(),
                self.continue_preferences()?.up_next_from_furthest_episode,
                false,
                true,
                self.tracking().rewatch_of(&m.id).as_ref(),
            )
        } else {
            None
        };
        let target = if let Some(action) = &series_action {
            let pair = action.season_number.zip(action.episode_number);
            Some(
                m.videos
                    .iter()
                    .find(|v| match pair {
                        Some(_) => v.season.zip(v.episode) == pair,
                        None => episode_playback_id(m, v) == action.video_id,
                    })
                    .map(|v| v.id.clone())
                    .filter(|id| !id.is_empty())
                    .unwrap_or_else(|| action.video_id.clone()),
            )
        } else if m.kind == "movie" {
            Some(m.default_video_id.clone().unwrap_or_else(|| m.id.clone()))
        } else {
            m.default_video_id.clone().filter(|_| m.videos.is_empty())
        };
        let movie_resume = !series
            && entries.iter().any(|e| {
                e.parent_meta_id == m.id
                    && e.parent_meta_type.eq_ignore_ascii_case(&m.kind)
                    && e.is_in_progress_for_continue_watching()
            });
        Ok(DetailsState {
            episode_progress,
            season_text_mode,
            watched: title.poster_watched,
            watched_episodes,
            rewatched_episodes,
            rewatching: title.has_active_rewatch,
            target,
            series_action,
            movie_resume,
            shuffle,
            own_rating: self.tracking().rating(m),
        })
    }
    pub(crate) fn set_season_text_mode(&self, enabled: bool) -> Result<()> {
        self.db
            .set_setting(
                &nuvio_storage::profile_setting_key("season_view_mode", self.profile),
                if enabled { "text" } else { "posters" },
            )
            .map_err(err)
    }
    pub(crate) fn toggle_title_watched(
        &self,
        m: &MetaDetails,
        ep: Option<&MetaVideo>,
    ) -> Result<DetailsState> {
        let Some(episode) = ep else {
            self.tracking().toggle_title(m);
            return self.details_state(m);
        };
        if !nuvio_trackers::series::is_released_by(episode.released.as_deref(), episode.available, now()) {
            return Err("This episode has not been released.".into());
        }
        let video_index = m.videos.iter().position(|video| video.id == episode.id);
        let video_index = video_index.ok_or("Episode unavailable.")?;
        let title = self.tracking().title_watched(m);
        let watched = title
            .episodes
            .get(video_index)
            .is_some_and(|episode| episode.watched);
        self.tracking()
            .toggle_episodes(m, Toggled::Episode { video_index }, watched)?;
        self.details_state(m)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_trackers::WatchProgressEntry;
    #[test]
    fn title_actions_preserve_profile_and_unreleased_episodes() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let main = Data::new(db.clone(), 1, 1).unwrap();
        let other = Data::new(db, 2, 2).unwrap();
        let mut movie = MetaDetails {
            id: "fixture".into(),
            kind: "movie".into(),
            name: "Movie".into(),
            ..Default::default()
        };
        main.set_season_text_mode(true).unwrap();
        assert!(main.details_state(&movie).unwrap().season_text_mode);
        assert!(!other.details_state(&movie).unwrap().season_text_mode);
        assert!(main.toggle_title_watched(&movie, None).unwrap().watched);
        assert!(!other.details_state(&movie).unwrap().watched);
        assert!(!main.toggle_title_watched(&movie, None).unwrap().watched);
        movie.kind = "series".into();
        movie.videos = vec![
            MetaVideo {
                id: "released".into(),
                available: true,
                season: Some(1),
                episode: Some(1),
                released: Some("2005-01-01".into()),
                ..Default::default()
            },
            MetaVideo {
                id: "future".into(),
                available: true,
                season: Some(2),
                episode: Some(1),
                released: Some("2099-01-01".into()),
                ..Default::default()
            },
        ];
        assert_eq!(
            main.details_state(&movie).unwrap().target.as_deref(),
            Some("released")
        );
        assert!(main.toggle_title_watched(&movie, Some(&movie.videos[1])).is_err());
        let status = main.toggle_title_watched(&movie, None).unwrap();
        assert!(status.watched && status.watched_episodes.contains("released"));
    }

    #[test]
    fn play_follows_the_watched_episodes_instead_of_the_first_gap() {
        use nuvio_trackers::primary_action::SeriesPrimaryActionKind as Kind;
        let db = Arc::new(Database::open_in_memory().unwrap());
        let data = Data::new(db.clone(), 1, 1).unwrap();
        let episode = |season, episode| MetaVideo {
            id: format!("source-{season}-{episode}"),
            available: true,
            season: Some(season),
            episode: Some(episode),
            released: Some("2005-01-01".into()),
            ..Default::default()
        };
        let show = MetaDetails {
            id: "show".into(),
            kind: "series".into(),
            videos: vec![
                episode(1, 1),
                episode(1, 2),
                episode(2, 1),
                episode(2, 2),
                episode(2, 3),
            ],
            ..Default::default()
        };
        let state = data.details_state(&show).unwrap();
        assert_eq!(state.target.as_deref(), Some("source-1-1"));
        assert_eq!(state.series_action.unwrap().kind, Kind::Play);

        db.set_setting(
            &nuvio_storage::profile_setting_key(nuvio_trackers::preferences::STORAGE_KEY, 1),
            r#"{"dismissedNextUpKeys":["show"]}"#,
        )
        .unwrap();
        assert!(data.continue_preferences().unwrap().is_dismissed("show"));
        let state = data.toggle_title_watched(&show, Some(&show.videos[3])).unwrap();
        assert!(!data.continue_preferences().unwrap().is_dismissed("show"));
        assert_eq!(state.target.as_deref(), Some("source-2-3"));
        assert_eq!(state.series_action.unwrap().kind, Kind::UpNext);

        let mut row = WatchProgressEntry::new("series", "show", "series", "show:1:2", "Show");
        (row.season_number, row.episode_number) = (Some(1), Some(2));
        (row.last_position_ms, row.duration_ms) = (300_000, 1_200_000);
        row.last_updated_epoch_ms = now() + 1_000;
        db.update_watch_progress(1, |_| {
            let mut state = nuvio_trackers::WatchProgressState::default();
            state.apply_external_progress(vec![row.clone()]);
            (Some(state.encode()), ())
        })
        .unwrap();
        let state = data.details_state(&show).unwrap();
        assert_eq!(state.target.as_deref(), Some("source-1-2"));
        assert_eq!(state.series_action.unwrap().kind, Kind::Resume);

        for i in [0, 1, 2] {
            assert!(
                !data
                    .toggle_title_watched(&show, Some(&show.videos[i]))
                    .unwrap()
                    .watched
            );
        }
        assert!(
            data.toggle_title_watched(&show, Some(&show.videos[4]))
                .unwrap()
                .watched
        );
    }
}

#[derive(Clone, Copy)]
pub(crate) enum EpisodeScope {
    Previous,
    Season,
}

pub(crate) fn scoped_episodes<'a>(
    meta: &'a MetaDetails,
    target: &str,
    scope: EpisodeScope,
    stamp: i64,
) -> Result<Vec<&'a MetaVideo>> {
    use nuvio_trackers::series::{
        is_released_by, previous_released_episodes_before, released_episodes_for_season,
    };
    if !is_series_like(&meta.kind, true) {
        return Err("Episode group actions require an episodic title.".into());
    }
    let mut ids = std::collections::HashMap::new();
    let mut coordinates = std::collections::HashMap::new();
    for video in &meta.videos {
        *ids.entry(video.id.as_str()).or_insert(0_u32) += 1;
        if let Some(pair) = video.season.zip(video.episode) {
            *coordinates.entry(pair).or_insert(0_u32) += 1;
        }
    }
    let known = |ep: &MetaVideo| {
        if ep.id.is_empty() || ids.get(ep.id.as_str()) != Some(&1) {
            return false;
        }
        ep.season.zip(ep.episode).is_some_and(|(season, episode)| {
            season >= 0 && episode > 0 && coordinates.get(&(season, episode)) == Some(&1)
        })
    };
    let target = meta
        .videos
        .iter()
        .find(|ep| {
            ep.id == target && known(ep) && is_released_by(ep.released.as_deref(), ep.available, stamp)
        })
        .ok_or("The selected episode cannot be identified safely.")?;
    let result = match scope {
        EpisodeScope::Previous => previous_released_episodes_before(meta, target, stamp),
        EpisodeScope::Season => released_episodes_for_season(meta, target.season, stamp),
    };
    if result.len() > 2_048
        || !result
            .iter()
            .all(|ep| known(ep) && is_released_by(ep.released.as_deref(), ep.available, stamp))
    {
        return Err("Some released episodes cannot be identified safely.".into());
    }
    Ok(result)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SeasonScope {
    Current,
    Previous,
}

pub(crate) fn scoped_season(
    meta: &MetaDetails,
    season: i32,
    scope: SeasonScope,
    stamp: i64,
) -> Result<Vec<&MetaVideo>> {
    use nuvio_trackers::series::{
        is_released_by, released_episodes_before_season, released_episodes_for_season,
    };
    if season <= 0 || !is_series_like(&meta.kind, true) {
        return Err("Choose an identifiable regular season.".into());
    }
    let mut ids = std::collections::HashMap::new();
    let mut coordinates = std::collections::HashMap::new();
    for video in &meta.videos {
        *ids.entry(video.id.as_str()).or_insert(0_u32) += 1;
        if let Some(pair) = video.season.zip(video.episode) {
            *coordinates.entry(pair).or_insert(0_u32) += 1;
        }
    }
    let safe = |set: &[&MetaVideo]| {
        set.len() <= 2_048
            && set.iter().all(|ep| {
                !ep.id.trim().is_empty()
                    && ids.get(ep.id.as_str()) == Some(&1)
                    && ep
                        .season
                        .zip(ep.episode)
                        .is_some_and(|(s, e)| s > 0 && e > 0 && coordinates.get(&(s, e)) == Some(&1))
                    && is_released_by(ep.released.as_deref(), ep.available, stamp)
            })
    };
    let current = released_episodes_for_season(meta, Some(season), stamp);
    if current.is_empty() || !safe(&current) {
        return Err("This season has no safely identifiable released episodes.".into());
    }
    if scope == SeasonScope::Current {
        return Ok(current);
    }
    let earlier = released_episodes_before_season(meta, season, stamp);
    if !safe(&earlier) {
        return Err("Earlier seasons contain ambiguous episode identities.".into());
    }
    Ok(earlier)
}

impl Data {
    pub(crate) fn toggle_episode_group(
        &self,
        meta: &MetaDetails,
        target: &str,
        scope: EpisodeScope,
        expected: &[(String, bool)],
    ) -> Result<DetailsState> {
        let episodes = scoped_episodes(meta, target, scope, now())?;
        let video_index = meta.videos.iter().position(|video| video.id == target);
        let video_index = video_index.ok_or("Episode unavailable.")?;
        let toggled = match (scope, meta.videos[video_index].season) {
            (EpisodeScope::Season, Some(season)) => Toggled::Season { season },
            _ => Toggled::Previous { video_index },
        };
        self.toggle_as_shown(meta, &episodes, expected, toggled)
    }

    pub(crate) fn update_season_watched(
        &self,
        meta: &MetaDetails,
        season: i32,
        scope: SeasonScope,
        expected: &[(String, bool)],
    ) -> Result<DetailsState> {
        let episodes = scoped_season(meta, season, scope, now())?;
        let toggled = match scope {
            SeasonScope::Current => Toggled::Season { season },
            SeasonScope::Previous => Toggled::PreviousSeasons { season },
        };
        self.toggle_as_shown(meta, &episodes, expected, toggled)
    }

    /// `expected` is what the menu showed. The history may have changed under it.
    fn toggle_as_shown(
        &self,
        meta: &MetaDetails,
        episodes: &[&MetaVideo],
        expected: &[(String, bool)],
        toggled: Toggled,
    ) -> Result<DetailsState> {
        if episodes.is_empty() {
            return Err("There are no released episodes in this group.".into());
        }
        let title = self.tracking().title_watched(meta);
        let seen: std::collections::HashMap<_, _> = meta
            .videos
            .iter()
            .zip(&title.episodes)
            .map(|(video, episode)| (video.id.as_str(), episode.watched))
            .collect();
        let now = episodes.iter().map(|episode| {
            let watched = seen.get(episode.id.as_str()).copied().unwrap_or_default();
            (episode.id.clone(), watched)
        });
        let all_watched = expected.iter().all(|(_, watched)| *watched);
        let only_marks = matches!(toggled, Toggled::PreviousSeasons { .. });
        if !now.eq(expected.iter().cloned()) || only_marks && all_watched {
            return Err("Watched activity changed. Reopen the watched actions and try again.".into());
        }
        self.tracking().toggle_episodes(meta, toggled, all_watched)?;
        self.details_state(meta)
    }
}

#[cfg(test)]
mod episode_group_service_tests {
    use super::*;
    use nuvio_trackers::WatchProgressEntry;
    #[test]
    fn episode_group_rejects_stale_and_ambiguous_actions_and_keeps_other_progress() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let data = Data::new(db.clone(), 1, 1).unwrap();
        let other = Data::new(db.clone(), 2, 2).unwrap();
        let mut meta = MetaDetails {
            kind: "series".into(),
            id: "tt1234567".into(),
            name: "Synthetic title".into(),
            videos: (1..=3)
                .map(|e| MetaVideo {
                    id: format!("alt-{e}"),
                    season: Some(1),
                    episode: Some(e),
                    available: true,
                    released: Some(if e == 3 { "2099-01-01" } else { "2000-01-01" }.into()),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let row = |video: &str, episode| {
            let mut p = WatchProgressEntry::new("series", &meta.id, "series", video, "Fixture");
            p.season_number = Some(1);
            p.episode_number = Some(episode);
            p.last_position_ms = 25_000;
            p.duration_ms = 120_000;
            p.last_updated_epoch_ms = now();
            p
        };
        let mut p = WatchProgressState::default();
        let playback = |i: usize| episode_playback_id(&meta, &meta.videos[i]);
        p.apply_playback(row(&playback(0), 1), false);
        p.apply_playback(row(&playback(1), 2), false);
        db.update_watch_progress(1, |_| (Some(p.encode()), ())).unwrap();
        let expected = vec![("alt-1".into(), false)];
        let view = data
            .toggle_episode_group(&meta, "alt-2", EpisodeScope::Previous, &expected)
            .unwrap();
        assert_eq!(view.watched_episodes.len(), 1);
        assert!(view.watched_episodes.contains("alt-1"));
        assert_eq!(data.progress().unwrap().entries().len(), 1);
        assert_eq!(data.progress().unwrap().entries()[0].video_id, playback(1));
        assert!(other.details_state(&meta).unwrap().watched_episodes.is_empty());
        let prior = db.watched_payload(1).unwrap();
        assert!(
            data.toggle_episode_group(&meta, "alt-2", EpisodeScope::Previous, &expected)
                .is_err()
        );
        let mut duplicate = meta.videos[1].clone();
        duplicate.id = "ambiguous-alt".into();
        meta.videos.push(duplicate);
        assert!(
            data.toggle_episode_group(&meta, "alt-2", EpisodeScope::Season, &expected)
                .is_err()
        );
        assert_eq!(db.watched_payload(1).unwrap(), prior);
    }
}

#[cfg(test)]
mod season_actions_service_tests {
    use super::*;
    use nuvio_trackers::WatchProgressEntry;

    #[test]
    fn previous_seasons_marks_released_main_members_and_rejects_stale_requests() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let data = Data::new(db.clone(), 1, 1).unwrap();
        let other = Data::new(db.clone(), 2, 2).unwrap();
        let mut meta = MetaDetails {
            kind: "series".into(),
            id: "tt1234567".into(),
            name: "Synthetic title".into(),
            videos: [
                (0, 1, "2005-01-01"),
                (1, 1, "2005-01-01"),
                (1, 2, "2005-01-02"),
                (1, 3, "2099-01-01"),
                (2, 1, "2005-01-01"),
                (3, 1, "2005-01-01"),
            ]
            .into_iter()
            .map(|(s, e, release)| MetaVideo {
                id: format!("episode-{s}-{e}"),
                season: Some(s),
                episode: Some(e),
                available: true,
                released: Some(release.into()),
                ..Default::default()
            })
            .collect(),
            ..Default::default()
        };
        let row = |s, e, completed| {
            let video = meta
                .videos
                .iter()
                .find(|v| (v.season, v.episode) == (Some(s), Some(e)));
            let video = episode_playback_id(&meta, video.unwrap());
            let mut p = WatchProgressEntry::new("series", &meta.id, "series", &video, "Fixture");
            p.season_number = Some(s);
            p.episode_number = Some(e);
            p.last_position_ms = if completed { 117_000 } else { 25_000 };
            p.is_completed = completed;
            p.duration_ms = 120_000;
            p.last_updated_epoch_ms = now();
            p
        };
        let mut progress = WatchProgressState::default();
        for (s, e, done) in [
            (0, 1, false),
            (1, 1, true),
            (1, 2, false),
            (1, 3, false),
            (2, 1, false),
            (3, 1, false),
        ] {
            progress.apply_playback(row(s, e, done), false);
        }
        db.update_watch_progress(1, |_| (Some(progress.encode()), ()))
            .unwrap();
        let expected = vec![("episode-1-1".into(), true), ("episode-1-2".into(), false)];
        assert!(scoped_season(&meta, 0, SeasonScope::Current, now()).is_err());
        assert!(
            scoped_season(&meta, 1, SeasonScope::Previous, now())
                .unwrap()
                .is_empty()
        );
        let result = data
            .update_season_watched(&meta, 2, SeasonScope::Previous, &expected)
            .unwrap();
        assert_eq!(result.watched_episodes.len(), 2);
        for id in ["episode-1-1", "episode-1-2"] {
            assert!(result.watched_episodes.contains(id));
        }
        let remaining_progress = || {
            data.progress()
                .unwrap()
                .entries()
                .into_iter()
                .map(|r| (r.season_number.unwrap(), r.episode_number.unwrap()))
                .collect::<std::collections::BTreeSet<_>>()
        };
        let remaining = [(0, 1), (1, 3), (2, 1), (3, 1)].into_iter().collect();
        assert_eq!(remaining_progress(), remaining);
        let watched = db.watched_payload(1).unwrap();
        assert!(
            data.update_season_watched(&meta, 2, SeasonScope::Previous, &expected)
                .is_err()
        );
        let all_seen = vec![("episode-1-1".into(), true), ("episode-1-2".into(), true)];
        assert!(
            data.update_season_watched(&meta, 2, SeasonScope::Previous, &all_seen)
                .is_err()
        );
        let mut duplicate = meta.videos[1].clone();
        duplicate.id = "ambiguous-alt".into();
        meta.videos.push(duplicate);
        assert!(
            data.update_season_watched(&meta, 2, SeasonScope::Previous, &all_seen)
                .is_err()
        );
        assert_eq!(db.watched_payload(1).unwrap(), watched);
        assert_eq!(remaining_progress(), remaining);
        assert!(other.details_state(&meta).unwrap().watched_episodes.is_empty());
        assert!(other.progress().unwrap().entries().is_empty());
    }
}
