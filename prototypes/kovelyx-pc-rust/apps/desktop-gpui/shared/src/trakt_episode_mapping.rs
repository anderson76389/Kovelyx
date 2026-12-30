//! `TraktEpisodeMappingService`: the addon and Trakt episode lists of a show, fetched once
//! each (concurrent callers share the fetch) and cached for the session, and the mappings
//! between them. The rules live in `nuvio_trackers::trakt_episode_mapping`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use nuvio_trackers::trakt_episode_mapping::{
    self as rules, AddonEpisodeResolution, EpisodeMappingEntry, TraktEpisodeResolution,
    addon_episode_entries, has_same_season_numbers, has_same_season_structure,
};
use tokio::sync::OnceCell;

use crate::api::ApiState;

type Lists = Mutex<HashMap<String, Arc<OnceCell<Vec<EpisodeMappingEntry>>>>>;

#[derive(Default)]
pub struct TraktEpisodeMapping {
    addon_episodes: Lists,
    trakt_episodes: Lists,
    mappings: Mutex<HashMap<String, EpisodeMappingEntry>>,
    reverse_mappings: Mutex<HashMap<String, EpisodeMappingEntry>>,
}

fn cell(map: &Lists, key: &str) -> Arc<OnceCell<Vec<EpisodeMappingEntry>>> {
    map.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(key.to_owned())
        .or_default()
        .clone()
}

impl TraktEpisodeMapping {
    pub(crate) fn memory_stats(&self) -> Vec<(&'static str, usize, usize)> {
        let mut entries = 0usize;
        let mut bytes = 0usize;
        for map in [&self.addon_episodes, &self.trakt_episodes] {
            let map = map.lock().unwrap_or_else(PoisonError::into_inner);
            entries += map.len();
            bytes += map
                .iter()
                .map(|(key, cell)| {
                    key.len()
                        + 48
                        + cell
                            .get()
                            .map_or(0, |list| list.len() * std::mem::size_of::<EpisodeMappingEntry>())
                })
                .sum::<usize>();
        }
        for map in [&self.mappings, &self.reverse_mappings] {
            let map = map.lock().unwrap_or_else(PoisonError::into_inner);
            entries += map.len();
            bytes += map
                .iter()
                .map(|(key, value)| {
                    key.len()
                        + std::mem::size_of::<EpisodeMappingEntry>() * 2
                        + 24
                        + usize::from(value.title.is_some()) * 96
                })
                .sum::<usize>();
        }
        vec![("trakt.episode_mapping", entries, bytes)]
    }

    /// `clearCache` (on disconnect).
    pub fn clear(&self) {
        self.addon_episodes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.trakt_episodes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.mappings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.reverse_mappings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// `getAddonEpisodes` / `fetchAddonEpisodes`: the first meta (by type and id candidate,
    /// 3.5 s each) that lists numbered episodes. An empty answer is cached too.
    pub(crate) async fn addon_episodes(
        &self,
        api: &ApiState,
        content_id: &str,
        content_type: &str,
    ) -> Vec<EpisodeMappingEntry> {
        let key = format!("{}|{}", content_type.trim().to_lowercase(), content_id.trim());
        cell(&self.addon_episodes, &key)
            .get_or_init(|| async {
                for kind in rules::addon_episode_type_candidates(content_type) {
                    for id in rules::addon_episode_id_candidates(content_id) {
                        let meta = tokio::time::timeout(
                            Duration::from_millis(3_500),
                            crate::api::fetch_meta(api, &kind, &id),
                        )
                        .await;
                        if let Ok(Ok(meta)) = meta {
                            let episodes = addon_episode_entries(&meta.videos);
                            if !episodes.is_empty() {
                                return episodes;
                            }
                        }
                    }
                }
                Vec::new()
            })
            .await
            .clone()
    }

    /// `getTraktEpisodes`: `/shows/{id}/seasons?extended=full,episodes`; a failed request is not
    /// cached.
    async fn trakt_episodes(&self, api: &ApiState, show_lookup_id: &str) -> Vec<EpisodeMappingEntry> {
        let cell = cell(&self.trakt_episodes, show_lookup_id);
        let result = cell
            .get_or_try_init(|| async {
                let (client, token) = crate::trakt::authorized_client(api).await.ok_or(())?;
                let response = client
                    .send_raw(
                        api.addon_client().http(),
                        &token,
                        "GET",
                        &format!("/shows/{show_lookup_id}/seasons?extended=full,episodes"),
                        nuvio_trackers::trakt_progress::TRAKT_WATCHED_MAX_RESPONSE_BODY_BYTES,
                    )
                    .await
                    .map_err(|_| ())?;
                if !(200..=299).contains(&response.status) {
                    return Err(());
                }
                Ok::<_, ()>(rules::parse_trakt_seasons_payload(&response.body))
            })
            .await;
        result.cloned().unwrap_or_default()
    }

    /// `resolveAddonEpisode`: the addon number of a Trakt episode (Trakt → addon).
    pub async fn resolve_addon_episode(
        &self,
        api: &ApiState,
        content_id: &str,
        content_type: &str,
        season: Option<i32>,
        episode: Option<i32>,
        episode_title: Option<&str>,
    ) -> AddonEpisodeResolution {
        let (Some(season), Some(episode)) = (season, episode) else {
            return AddonEpisodeResolution::Unchanged;
        };
        if content_id.trim().is_empty() || content_type.trim().is_empty() {
            return AddonEpisodeResolution::Unchanged;
        }
        let key = format!(
            "reverse|{}|{}|{season}|{episode}|{}",
            content_type.trim().to_lowercase(),
            content_id.trim(),
            episode_title
                .map(|title| title.trim().to_lowercase())
                .unwrap_or_default()
        );
        if let Some(mapped) = self
            .reverse_mappings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
        {
            return AddonEpisodeResolution::Mapped(mapped.clone());
        }
        let addon = self.addon_episodes(api, content_id, content_type).await;
        if addon.is_empty() {
            return AddonEpisodeResolution::Unavailable;
        }
        let Some(lookup) = rules::resolve_show_lookup_id(Some(content_id), None) else {
            return AddonEpisodeResolution::Unchanged;
        };
        let trakt = self.trakt_episodes(api, &lookup).await;
        if trakt.is_empty() {
            return AddonEpisodeResolution::Unavailable;
        }
        let addon_has_episode = addon
            .iter()
            .any(|entry| entry.season == season && entry.episode == episode);
        if addon_has_episode && has_same_season_numbers(&addon, &trakt) {
            return AddonEpisodeResolution::Unchanged;
        }
        let Some(mapped) =
            rules::reverse_remap_episode_by_title_or_index(season, episode, episode_title, &addon, &trakt)
        else {
            return AddonEpisodeResolution::Unchanged;
        };
        self.reverse_mappings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, mapped.clone());
        AddonEpisodeResolution::Mapped(mapped)
    }

    /// `resolveEpisodeMapping`: the Trakt number of an addon episode, when it is another one.
    #[allow(clippy::too_many_arguments)]
    pub async fn resolve_episode_mapping(
        &self,
        api: &ApiState,
        content_id: Option<&str>,
        content_type: Option<&str>,
        video_id: Option<&str>,
        season: Option<i32>,
        episode: Option<i32>,
        episode_title: Option<&str>,
    ) -> Option<EpisodeMappingEntry> {
        match self
            .resolve_trakt_episode(
                api,
                content_id,
                content_type,
                video_id,
                season,
                episode,
                episode_title,
            )
            .await
        {
            TraktEpisodeResolution::Mapped(entry) => Some(entry),
            TraktEpisodeResolution::Unchanged | TraktEpisodeResolution::Unavailable => None,
        }
    }

    /// `resolveTraktEpisode`: the Trakt number of an addon episode (addon → Trakt).
    #[allow(clippy::too_many_arguments)]
    pub async fn resolve_trakt_episode(
        &self,
        api: &ApiState,
        content_id: Option<&str>,
        content_type: Option<&str>,
        video_id: Option<&str>,
        season: Option<i32>,
        episode: Option<i32>,
        episode_title: Option<&str>,
    ) -> TraktEpisodeResolution {
        let content_id = content_id.map(str::trim).filter(|id| !id.is_empty());
        let content_type = content_type
            .map(|kind| kind.trim().to_lowercase())
            .filter(|kind| !kind.is_empty());
        let (Some(content_id), Some(content_type), Some(season), Some(episode)) =
            (content_id, content_type, season, episode)
        else {
            return TraktEpisodeResolution::Unchanged;
        };
        let key = format!(
            "{content_type}|{content_id}|{}|{season}|{episode}",
            video_id.map(str::trim).unwrap_or_default()
        );
        if let Some(mapped) = self
            .mappings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
        {
            return TraktEpisodeResolution::Mapped(mapped.clone());
        }
        let addon = self.addon_episodes(api, content_id, &content_type).await;
        if addon.is_empty() {
            return TraktEpisodeResolution::Unavailable;
        }
        let Some(lookup) = rules::resolve_show_lookup_id(Some(content_id), video_id) else {
            return TraktEpisodeResolution::Unchanged;
        };
        let trakt = self.trakt_episodes(api, &lookup).await;
        if trakt.is_empty() {
            return TraktEpisodeResolution::Unavailable;
        }
        if has_same_season_structure(&addon, &trakt) {
            return TraktEpisodeResolution::Unchanged;
        }
        let Some(mapped) = rules::remap_episode_by_title_or_index(
            season,
            episode,
            video_id,
            episode_title,
            &addon,
            &trakt,
            has_same_season_numbers(&addon, &trakt),
        ) else {
            return TraktEpisodeResolution::Unavailable;
        };
        self.mappings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, mapped.clone());
        TraktEpisodeResolution::Mapped(mapped)
    }
}
