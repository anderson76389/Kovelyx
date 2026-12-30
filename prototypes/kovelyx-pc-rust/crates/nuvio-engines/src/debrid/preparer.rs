//! `DirectDebridStreamPreparer`: once a search settles, the first Debrid results (up to the
//! instant-playback limit) are resolved in the background so they play at once.
//!
//! `StreamAutoPlaySelector` and the stream auto-play settings are not ported; with the upstream
//! default (`StreamAutoPlayMode.MANUAL`) there is no auto-play pick or regex to put first, so the
//! candidates keep the list order.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use nuvio_core::streams::StreamItem;

use super::direct_resolver::{DirectDebridPlayableResult, DirectDebridPlaybackResolver};
use super::settings::DebridSettings;

const MAX_BACKGROUND_PREPARES_PER_MINUTE: usize = 6;
const MAX_BACKGROUND_PREPARES_PER_HOUR: usize = 30;
const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(60 * 60);

static BUDGET: Mutex<(VecDeque<Instant>, VecDeque<Instant>)> = Mutex::new((VecDeque::new(), VecDeque::new()));

/// `consumeBackgroundBudget`: 6 starts a minute, 30 an hour.
fn consume_background_budget() -> bool {
    let now = Instant::now();
    let mut budget = BUDGET.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (minute, hour) = &mut *budget;
    while minute
        .front()
        .is_some_and(|start| now.duration_since(*start) > MINUTE)
    {
        minute.pop_front();
    }
    while hour
        .front()
        .is_some_and(|start| now.duration_since(*start) > HOUR)
    {
        hour.pop_front();
    }
    if minute.len() >= MAX_BACKGROUND_PREPARES_PER_MINUTE || hour.len() >= MAX_BACKGROUND_PREPARES_PER_HOUR {
        return false;
    }
    minute.push_back(now);
    hour.push_back(now);
    true
}

/// `preparationKey`.
pub fn preparation_key(stream: &StreamItem) -> String {
    if let Some(resolve) = &stream.client_resolve {
        return [
            resolve.service.clone().unwrap_or_default().to_lowercase(),
            resolve.info_hash.clone().unwrap_or_default().to_lowercase(),
            resolve
                .file_idx
                .map(|index| index.to_string())
                .unwrap_or_default(),
            resolve.filename.clone().unwrap_or_default().to_lowercase(),
            resolve.torrent_name.clone().unwrap_or_default().to_lowercase(),
            resolve.magnet_uri.clone().unwrap_or_default().to_lowercase(),
        ]
        .join("|");
    }
    [
        stream.addon_id.to_lowercase(),
        stream.info_hash.clone().unwrap_or_default().to_lowercase(),
        stream.file_idx.map(|index| index.to_string()).unwrap_or_default(),
        stream
            .behavior_hints
            .filename
            .clone()
            .unwrap_or_default()
            .to_lowercase(),
        stream.playable_direct_url().unwrap_or_default().to_lowercase(),
        stream.name.clone().unwrap_or_default().to_lowercase(),
        stream.title.clone().unwrap_or_default().to_lowercase(),
    ]
    .join("|")
}

/// `prioritizeCandidates` (manual auto-play mode: list order).
pub fn prioritize_candidates(streams: &[StreamItem], limit: i32) -> Vec<StreamItem> {
    if limit <= 0 {
        return Vec::new();
    }
    let mut keys: Vec<String> = Vec::new();
    let mut candidates = Vec::new();
    for stream in streams {
        if stream.playable_direct_url().is_some()
            || !stream.is_addon_debrid_candidate()
            || !(stream.is_direct_debrid_stream() || stream.is_cached_debrid_torrent_stream())
        {
            continue;
        }
        let key = preparation_key(stream);
        if !keys.contains(&key) {
            keys.push(key);
            candidates.push(stream.clone());
        }
    }
    candidates.truncate(limit as usize);
    candidates
}

/// `replacePreparedStream`: every stream with the prepared one's key takes it, keeping its own
/// addon name, addon id and source name.
pub fn replace_prepared_stream(
    streams: &mut [StreamItem],
    original: &StreamItem,
    prepared: &StreamItem,
) -> bool {
    let key = preparation_key(original);
    let mut changed = false;
    for stream in streams.iter_mut() {
        if preparation_key(stream) == key {
            let mut replacement = prepared.clone();
            replacement.addon_name = stream.addon_name.clone();
            replacement.addon_id = stream.addon_id.clone();
            replacement.source_name = stream.source_name.clone();
            *stream = replacement;
            changed = true;
        }
    }
    changed
}

/// `prepare`: the prepared `(original, prepared)` pairs, in order.
pub async fn prepare(
    resolver: &DirectDebridPlaybackResolver,
    settings: &DebridSettings,
    streams: &[StreamItem],
    season: Option<i32>,
    episode: Option<i32>,
) -> Vec<(StreamItem, StreamItem)> {
    let limit = settings.instant_playback_preparation_limit;
    if !settings.can_resolve_playable_links() || limit <= 0 {
        return Vec::new();
    }
    let eligible: Vec<StreamItem> = streams
        .iter()
        .filter(|stream| DirectDebridPlaybackResolver::should_resolve_to_playable_stream(settings, stream))
        .cloned()
        .collect();
    let mut prepared = Vec::new();
    for stream in prioritize_candidates(&eligible, limit) {
        if let Some(cached) = resolver.cached_playable_stream(settings, &stream, season, episode) {
            prepared.push((stream, cached));
            continue;
        }
        if !consume_background_budget() {
            log::debug!("Skipping instant playback preparation; local debrid budget reached");
            break;
        }
        if let DirectDebridPlayableResult::Success { stream: resolved } = resolver
            .resolve_to_playable_stream(settings, &stream, season, episode, false)
            .await
            && resolved.playable_direct_url().is_some()
        {
            prepared.push((stream, *resolved));
        }
    }
    prepared
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_core::streams::{StreamClientResolve, StreamDebridCacheState, StreamDebridCacheStatus};

    fn direct(name: &str, service: &str, hash: &str) -> StreamItem {
        StreamItem {
            name: Some(name.into()),
            addon_id: "addon:test".into(),
            client_resolve: Some(StreamClientResolve {
                kind: Some("debrid".into()),
                service: Some(service.into()),
                info_hash: Some(hash.into()),
                is_cached: Some(true),
                ..StreamClientResolve::default()
            }),
            ..StreamItem::default()
        }
    }

    #[test]
    fn candidates_are_debrid_results_without_a_url_once_per_key() {
        let cached_torrent = StreamItem {
            info_hash: Some("abc".into()),
            addon_id: "addon:test".into(),
            debrid_cache_status: Some(StreamDebridCacheStatus {
                provider_id: "torbox".into(),
                provider_name: "Torbox".into(),
                state: StreamDebridCacheState::Cached,
                cached_name: None,
                cached_size: None,
            }),
            ..StreamItem::default()
        };
        let plain = StreamItem {
            url: Some("https://example.test/a.mkv".into()),
            addon_id: "addon:test".into(),
            ..StreamItem::default()
        };
        let streams = vec![
            plain,
            direct("One", "torbox", "h1"),
            direct("Duplicate", "torbox", "h1"),
            cached_torrent,
            direct("Two", "premiumize", "h2"),
        ];
        let names: Vec<Option<String>> = prioritize_candidates(&streams, 2)
            .into_iter()
            .map(|stream| stream.name)
            .collect();
        assert_eq!(names, [Some("One".into()), None]);
        assert!(prioritize_candidates(&streams, 0).is_empty());
    }

    #[test]
    fn prepared_streams_keep_their_addon_fields() {
        let original = direct("One", "torbox", "h1");
        let mut other_addon = original.clone();
        other_addon.addon_id = "addon:other".into();
        other_addon.addon_name = "Other".into();
        let mut streams = vec![original.clone(), other_addon];
        let mut prepared = original.clone();
        prepared.url = Some("https://cdn.test/one.mkv".into());
        prepared.addon_name = "ignored".into();
        assert!(replace_prepared_stream(&mut streams, &original, &prepared));
        assert_eq!(streams[0].url.as_deref(), Some("https://cdn.test/one.mkv"));
        assert_eq!(streams[1].addon_id, "addon:other");
        assert_eq!(streams[1].addon_name, "Other");
        assert_eq!(streams[1].url.as_deref(), Some("https://cdn.test/one.mkv"));
    }
}
