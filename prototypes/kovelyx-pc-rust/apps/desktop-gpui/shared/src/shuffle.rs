//! `features/shuffle`: profile-scoped shuffle settings stored in the active profile's settings
//! (`EpisodeShuffleRepository`), plus the sheet picker shell.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use nuvio_core::meta::{MetaDetails, MetaVideo};
use nuvio_trackers::shuffle::{
    EpisodeShuffle, EpisodeShuffleProfile, EpisodeShuffleSettings, RandomEpisodePicker, ShuffleSurface,
    watched_shuffle_episodes,
};
use serde::Serialize;
use tauri::AppHandle;

use crate::api::ApiState;
use crate::auth::ActiveApi;

const STORAGE_KEY: &str = "episode_shuffle";

fn shuffle() -> &'static Mutex<EpisodeShuffle> {
    static SHUFFLE: OnceLock<Mutex<EpisodeShuffle>> = OnceLock::new();
    SHUFFLE.get_or_init(|| Mutex::new(EpisodeShuffle::new()))
}

struct SheetPicker {
    profile: i32,
    content_id: String,
    picker: RandomEpisodePicker,
}

fn sheet_picker() -> &'static Mutex<Option<SheetPicker>> {
    static PICKER: OnceLock<Mutex<Option<SheetPicker>>> = OnceLock::new();
    PICKER.get_or_init(|| Mutex::new(None))
}

fn load_profile_for(api: &ApiState, profile_id: i32) -> EpisodeShuffleProfile {
    api.store_get(&nuvio_storage::profile_setting_key(STORAGE_KEY, profile_id))
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<EpisodeShuffleProfile>(&raw).ok())
        .unwrap_or_default()
}

fn persist_profile_for(api: &ApiState, profile_id: i32, profile: &EpisodeShuffleProfile) -> bool {
    let Ok(payload) = serde_json::to_string(profile) else {
        return false;
    };
    api.store_set(
        &nuvio_storage::profile_setting_key(STORAGE_KEY, profile_id),
        &payload,
    )
    .is_ok()
}

pub(crate) fn load_profile(api: &ApiState) -> EpisodeShuffleProfile {
    load_profile_for(api, api.profile())
}

fn persist_profile(api: &ApiState, profile: &EpisodeShuffleProfile) -> bool {
    persist_profile_for(api, api.profile(), profile)
}

pub(crate) fn clear() {
    shuffle().lock().unwrap_or_else(|e| e.into_inner()).clear();
    *sheet_picker().lock().unwrap_or_else(|e| e.into_inner()) = None;
    *HOME_VISIT.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub(crate) fn clear_local_state(api: &ApiState) {
    for profile_id in 1..=nuvio_sync::MAX_PROFILES {
        let _ = api.store_remove(&nuvio_storage::profile_setting_key(STORAGE_KEY, profile_id));
    }
    clear();
}

pub(crate) fn remove_profile(api: &ApiState, profile_id: i32) {
    let _ = api.store_remove(&nuvio_storage::profile_setting_key(STORAGE_KEY, profile_id));
    if HOME_VISIT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|(stored, _)| stored == profile_id)
    {
        *HOME_VISIT.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    let mut picker = sheet_picker().lock().unwrap_or_else(|e| e.into_inner());
    if picker.as_ref().is_some_and(|picker| picker.profile == profile_id) {
        *picker = None;
    }
}

#[tauri::command]
pub fn shuffle_profile_get(api: ActiveApi) -> EpisodeShuffleProfile {
    load_profile(&api)
}

#[tauri::command]
pub fn shuffle_set_available(api: ActiveApi, available: bool) -> bool {
    let mut profile = load_profile(&api);
    profile.available = available;
    persist_profile(&api, &profile)
}

#[tauri::command]
pub fn shuffle_save(
    api: ActiveApi,
    content_id: String,
    settings: EpisodeShuffleSettings,
    profile_id: Option<i32>,
) -> bool {
    if content_id.trim().is_empty() {
        return false;
    }
    let target = profile_id.unwrap_or_else(|| api.profile());
    let mut profile = load_profile_for(&api, target);
    profile.shows.insert(content_id.clone(), settings);
    let saved = persist_profile_for(&api, target, &profile);
    if saved {
        for surface in [
            ShuffleSurface::Detail,
            ShuffleSurface::Home,
            ShuffleSurface::Playback,
        ] {
            shuffle()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_selection(target, &content_id, surface);
        }
    }
    saved
}

/// One `EpisodeShuffleSheet` read: the counts of the sheet's picker.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShuffleSheetData {
    pub profile_id: i32,
    pub all_count: usize,
    pub unwatched_count: usize,
    pub watched_video_ids: Vec<String>,
}

/// Sheet picker result: the chosen episode and whether it has resumable progress.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShuffleSheetPick {
    pub video: MetaVideo,
    pub watched: bool,
    pub resume: bool,
}

fn sheet_entries(
    app: &AppHandle,
    api: &ActiveApi,
    meta: &MetaDetails,
) -> (Vec<nuvio_trackers::WatchProgressEntry>, HashSet<(i32, i32)>) {
    let shared = api.shared();
    let entries = crate::watch_progress::current_entries(app, &shared);
    let context =
        crate::watched::EpisodeWatchContext::load(app, &shared, api.profile(), meta, entries.clone());
    let watched = watched_shuffle_episodes(&meta.videos, |video| context.is_episode_watched(meta, video));
    (entries, watched)
}

fn make_picker(
    app: &AppHandle,
    api: &ActiveApi,
    meta: &MetaDetails,
) -> (RandomEpisodePicker, HashSet<(i32, i32)>) {
    let (entries, watched) = sheet_entries(app, api, meta);
    let progress = nuvio_trackers::shuffle::shuffle_episode_progress(&meta.id, &entries);
    let picker = RandomEpisodePicker::new(
        &meta.id,
        meta.videos.clone(),
        watched.clone(),
        progress,
        shuffle_seed(),
        nuvio_core::release_date::now_epoch_ms(),
    );
    (picker, watched)
}

#[tauri::command]
pub async fn shuffle_sheet_begin(app: AppHandle, api: ActiveApi, meta: MetaDetails) -> ShuffleSheetData {
    let (picker, watched) = make_picker(&app, &api, &meta);
    let data = ShuffleSheetData {
        profile_id: api.profile(),
        all_count: picker.count(true),
        unwatched_count: picker.count(false),
        watched_video_ids: meta
            .videos
            .iter()
            .filter(|video| watched.contains(&(video.season.unwrap_or(0), video.episode.unwrap_or(0))))
            .map(|video| video.id.clone())
            .collect(),
    };
    *sheet_picker().lock().unwrap_or_else(|e| e.into_inner()) = Some(SheetPicker {
        profile: api.profile(),
        content_id: meta.id,
        picker,
    });
    data
}

#[tauri::command]
pub fn shuffle_sheet_pick(
    app: AppHandle,
    api: ActiveApi,
    meta: MetaDetails,
    include_watched: bool,
) -> Option<ShuffleSheetPick> {
    let same = {
        let current = sheet_picker().lock().unwrap_or_else(|e| e.into_inner());
        current
            .as_ref()
            .is_some_and(|picker| picker.profile == api.profile() && picker.content_id == meta.id)
    };
    if !same {
        let (picker, _) = make_picker(&app, &api, &meta);
        *sheet_picker().lock().unwrap_or_else(|e| e.into_inner()) = Some(SheetPicker {
            profile: api.profile(),
            content_id: meta.id.clone(),
            picker,
        });
    }
    let (video, watched) = {
        let mut guard = sheet_picker().lock().unwrap_or_else(|e| e.into_inner());
        let picker = guard.as_mut()?;
        let video = picker.picker.pick(include_watched, None, true)?;
        let watched = picker.picker.is_watched(&video);
        (video, watched)
    };
    let shared = api.shared();
    let entries = crate::watch_progress::current_entries(&app, &shared);
    let resume = nuvio_trackers::shuffle::shuffle_episode_progress(&meta.id, &entries)
        .get(&(video.season.unwrap_or(0), video.episode.unwrap_or(0)))
        .is_some_and(|entry| {
            !entry.is_effectively_completed()
                && (entry.last_position_ms > 0 || entry.progress_fraction() > 0.0)
        });
    Some(ShuffleSheetPick {
        video,
        watched,
        resume,
    })
}

static HOME_VISIT: Mutex<Option<(i32, i64)>> = Mutex::new(None);

pub(crate) fn home_visit(profile: i32, visit: Option<i64>) -> i64 {
    let mut guard = HOME_VISIT.lock().unwrap_or_else(|e| e.into_inner());
    match visit {
        Some(visit) => {
            *guard = Some((profile, visit));
            visit
        }
        None => match *guard {
            Some((stored_profile, stored_visit)) if stored_profile == profile => stored_visit,
            _ => {
                let now = nuvio_core::release_date::now_epoch_ms();
                *guard = Some((profile, now));
                now
            }
        },
    }
}

/// Fetches the metadata of enabled shuffled shows that are not cached yet.
pub(crate) async fn prefetch_home_shuffle_meta(
    api: &std::sync::Arc<ApiState>,
    profile_id: i32,
    items: &[nuvio_trackers::ContinueWatchingItem],
    candidates: &[nuvio_trackers::next_up::Seed],
) -> bool {
    use futures::StreamExt;
    let profile = load_profile_for(api, profile_id);
    if !profile.available {
        return false;
    }
    let mut seen = HashSet::new();
    let item_targets = items
        .iter()
        .filter(|item| {
            profile
                .settings(&item.parent_meta_id, &item.parent_meta_type)
                .enabled
        })
        .map(|item| (item.parent_meta_type.clone(), item.parent_meta_id.clone()));
    let candidate_targets = candidates
        .iter()
        .filter(|seed| profile.settings(&seed.id, &seed.kind).enabled)
        .map(|seed| (seed.kind.clone(), seed.id.clone()));
    let targets: Vec<(String, String)> = item_targets
        .chain(candidate_targets)
        .filter(|(kind, id)| {
            api.shuffle_cached_meta(kind, id).is_none() && seen.insert((kind.clone(), id.clone()))
        })
        .collect();
    if targets.is_empty() {
        return false;
    }
    let results: Vec<Option<MetaDetails>> = futures::stream::iter(targets)
        .map(|(kind, id)| {
            let api = std::sync::Arc::clone(api);
            async move { crate::api::fetch_meta(&api, &kind, &id).await.ok() }
        })
        .buffered(4)
        .collect()
        .await;
    let mut cached = false;
    for meta in results.into_iter().flatten() {
        api.cache_meta(&meta.kind, &meta.id, &meta);
        cached = true;
    }
    cached
}

pub(crate) fn apply_home_shuffle_items(
    api: &std::sync::Arc<ApiState>,
    profile_id: i32,
    items: Vec<nuvio_trackers::ContinueWatchingItem>,
    candidates: &[nuvio_trackers::next_up::Seed],
    visible_progress: &[nuvio_trackers::WatchProgressEntry],
    progress: &[nuvio_trackers::WatchProgressEntry],
    visit: i64,
) -> Vec<nuvio_trackers::ContinueWatchingItem> {
    let profile = load_profile_for(api, profile_id);
    let watched = crate::watched::load(api, profile_id);
    let existing: HashSet<String> = items.iter().map(|item| item.parent_meta_id.clone()).collect();
    let mut resumable: std::collections::HashMap<String, &nuvio_trackers::WatchProgressEntry> =
        std::collections::HashMap::new();
    for entry in visible_progress {
        if !profile
            .settings(&entry.parent_meta_id, &entry.parent_meta_type)
            .enabled
            || entry.is_effectively_completed()
            || !(entry.last_position_ms > 0 || entry.progress_fraction() > 0.0)
        {
            continue;
        }
        let replace = resumable
            .get(&entry.parent_meta_id)
            .is_none_or(|current| entry.last_updated_epoch_ms > current.last_updated_epoch_ms);
        if replace {
            resumable.insert(entry.parent_meta_id.clone(), entry);
        }
    }
    let with_resumes: Vec<nuvio_trackers::ContinueWatchingItem> = items
        .into_iter()
        .map(|item| match resumable.get(&item.parent_meta_id) {
            Some(resume) if !(!item.is_next_up && item.video_id == resume.video_id) => {
                resume.to_continue_watching_item()
            }
            _ => item,
        })
        .collect();
    let mut seeds: Vec<nuvio_trackers::ContinueWatchingItem> = Vec::new();
    for candidate in candidates {
        if existing.contains(&candidate.id) || !profile.settings(&candidate.id, &candidate.kind).enabled {
            continue;
        }
        let Some(meta) = api.shuffle_cached_meta(&candidate.kind, &candidate.id) else {
            continue;
        };
        let Some(video) = meta.videos.first() else {
            continue;
        };
        let mut entry = nuvio_trackers::WatchProgressEntry::new(
            &candidate.kind,
            &candidate.id,
            &candidate.kind,
            &format!("{}:{}:{}", candidate.id, candidate.season, candidate.episode),
            &meta.name,
        );
        entry.logo = meta.logo.clone();
        entry.poster = meta.poster.clone();
        entry.background = meta.background.clone();
        entry.season_number = Some(candidate.season);
        entry.episode_number = Some(candidate.episode);
        entry.last_updated_epoch_ms = candidate.timestamp;
        entry.is_completed = true;
        seeds.push(entry.to_up_next_continue_watching_item(video));
    }
    let mut combined = with_resumes;
    combined.extend(seeds);
    with_shuffle(|shuffle| {
        nuvio_trackers::shuffle::apply_home_shuffle(
            combined,
            profile_id,
            &profile,
            progress,
            |meta_id, meta_kind, video| watched.is_watched(meta_id, meta_kind, video.season, video.episode),
            shuffle,
            visit,
            |meta_id, meta_kind| {
                api.shuffle_cached_meta(meta_kind, meta_id)
                    .map(|meta| meta.videos)
            },
        )
    })
}

fn shuffle_seed() -> u64 {
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    time ^ 0x9e37_79b9_7f4a_7c15
}

/// Helper for shell callers that need a mutable guard over the shuffle sessions.
pub(crate) fn with_shuffle<T>(f: impl FnOnce(&mut EpisodeShuffle) -> T) -> T {
    f(&mut shuffle().lock().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_net::{HttpClient, ImageCache, NetConfig};
    use nuvio_storage::Database;
    use std::sync::Arc;

    fn state(root: &std::path::Path) -> ApiState {
        let database = Arc::new(Database::open(&root.join("nuvio.db")).unwrap());
        let http = HttpClient::new(NetConfig::default()).unwrap();
        let images = ImageCache::new(http.clone(), root.join("images"), 1024).unwrap();
        ApiState::new(database, http, images)
    }

    #[test]
    fn settings_survive_reload_and_global_pause() {
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        let profile = api.profile();
        assert!(persist_profile_for(
            &api,
            profile,
            &EpisodeShuffleProfile {
                available: true,
                shows: [(
                    "show".to_string(),
                    EpisodeShuffleSettings {
                        enabled: true,
                        include_watched: true,
                    },
                )]
                .into_iter()
                .collect(),
            },
        ));
        clear();
        let loaded = load_profile_for(&api, profile);
        assert!(loaded.settings("show", "series").enabled);
        assert!(loaded.settings("show", "series").include_watched);
        let mut paused = loaded.clone();
        paused.available = false;
        assert!(persist_profile_for(&api, profile, &paused));
        assert!(!load_profile_for(&api, profile).settings("show", "series").enabled);
        let mut resumed = paused;
        resumed.available = true;
        assert!(persist_profile_for(&api, profile, &resumed));
        assert_eq!(
            load_profile_for(&api, profile).settings("show", "series"),
            EpisodeShuffleSettings {
                enabled: true,
                include_watched: true,
            }
        );
    }

    #[test]
    fn saving_another_profile_does_not_change_active_settings() {
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        let active = api.profile();
        let mut profile = EpisodeShuffleProfile {
            available: true,
            ..Default::default()
        };
        profile.shows.insert(
            "show".into(),
            EpisodeShuffleSettings {
                enabled: true,
                include_watched: false,
            },
        );
        assert!(persist_profile_for(&api, active, &profile));
        let mut other = EpisodeShuffleProfile {
            available: true,
            ..Default::default()
        };
        other.shows.insert(
            "show".into(),
            EpisodeShuffleSettings {
                enabled: true,
                include_watched: true,
            },
        );
        assert!(persist_profile_for(&api, active + 1, &other));
        assert!(
            !load_profile_for(&api, active)
                .shows
                .get("show")
                .unwrap()
                .include_watched
        );
        assert!(
            load_profile_for(&api, active + 1)
                .shows
                .get("show")
                .unwrap()
                .include_watched
        );
        other.shows.insert(
            "show".into(),
            EpisodeShuffleSettings {
                enabled: false,
                include_watched: true,
            },
        );
        assert!(persist_profile_for(&api, active + 1, &other));
        assert!(load_profile_for(&api, active).settings("show", "series").enabled);
    }

    #[test]
    fn account_wipe_removes_stored_shuffle_settings() {
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        let active = api.profile();
        let profile = EpisodeShuffleProfile {
            available: true,
            shows: [(
                "show".to_string(),
                EpisodeShuffleSettings {
                    enabled: true,
                    include_watched: true,
                },
            )]
            .into_iter()
            .collect(),
        };
        assert!(persist_profile_for(&api, active, &profile));
        assert!(persist_profile_for(&api, active + 1, &profile));
        clear_local_state(&api);
        assert_eq!(load_profile_for(&api, active), EpisodeShuffleProfile::default());
        assert_eq!(
            load_profile_for(&api, active + 1),
            EpisodeShuffleProfile::default()
        );
    }

    #[test]
    fn removing_a_profile_removes_its_shuffle_settings() {
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        let profile = EpisodeShuffleProfile {
            available: true,
            ..Default::default()
        };
        assert!(persist_profile_for(&api, 1, &profile));
        assert!(persist_profile_for(&api, 3, &profile));
        remove_profile(&api, 3);
        assert_eq!(load_profile_for(&api, 3), EpisodeShuffleProfile::default());
        assert_eq!(load_profile_for(&api, 1), profile);
    }
}
