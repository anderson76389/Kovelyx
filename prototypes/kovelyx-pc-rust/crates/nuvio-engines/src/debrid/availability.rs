//! `LocalDebridAvailabilityService`: which installed-addon torrents the active resolver account
//! has cached, written on each stream as `debridCacheStatus`.

use nuvio_core::streams::{StreamDebridCacheState, StreamDebridCacheStatus, StreamItem};

use super::direct_resolver::LocalDebridService;
use super::models::DebridProviderCapability;
use super::provider_apis::DebridProviderApis;
use super::settings::{DebridServiceCredential, DebridSettings};

fn is_final(state: Option<StreamDebridCacheState>) -> bool {
    matches!(
        state,
        Some(StreamDebridCacheState::Cached | StreamDebridCacheState::NotCached)
    )
}

/// `localAvailabilityHash`.
pub fn local_availability_hash(stream: &StreamItem) -> Option<String> {
    let hash = stream.info_hash.as_deref()?.trim().to_lowercase();
    (stream.is_installed_addon_stream() && stream.needs_local_debrid_resolve() && !hash.is_empty())
        .then_some(hash)
}

/// `cacheCheckAccount`: the active resolver account when it can check torrent caches.
pub fn cache_check_account(settings: &DebridSettings) -> Option<DebridServiceCredential> {
    if !settings.can_resolve_playable_links() {
        return None;
    }
    settings.active_resolver_credential().filter(|credential| {
        credential
            .provider
            .supports(DebridProviderCapability::LocalTorrentCacheCheck)
    })
}

fn state_of(stream: &StreamItem) -> Option<StreamDebridCacheState> {
    stream.debrid_cache_status.as_ref().map(|status| status.state)
}

/// `hasPendingCacheCheck`.
pub fn has_pending_cache_check(streams: &[StreamItem], settings: &DebridSettings) -> bool {
    cache_check_account(settings).is_some()
        && streams
            .iter()
            .any(|stream| local_availability_hash(stream).is_some() && !is_final(state_of(stream)))
}

fn status(account: &DebridServiceCredential, state: StreamDebridCacheState) -> StreamDebridCacheStatus {
    StreamDebridCacheStatus {
        provider_id: account.provider.id.into(),
        provider_name: account.provider.display_name.into(),
        state,
        cached_name: None,
        cached_size: None,
    }
}

/// `markChecking`.
pub fn mark_checking(streams: Vec<StreamItem>, settings: &DebridSettings) -> Vec<StreamItem> {
    let Some(account) = cache_check_account(settings) else {
        return streams;
    };
    streams
        .into_iter()
        .map(|mut stream| {
            if local_availability_hash(&stream).is_some()
                && state_of(&stream) != Some(StreamDebridCacheState::Cached)
            {
                stream.debrid_cache_status = Some(status(&account, StreamDebridCacheState::Checking));
            }
            stream
        })
        .collect()
}

/// `annotateCachedAvailability`: one cache check for every pending hash; a failed check marks
/// them `UNKNOWN`.
pub async fn annotate_cached_availability(
    streams: Vec<StreamItem>,
    settings: &DebridSettings,
    apis: &DebridProviderApis,
) -> Vec<StreamItem> {
    let Some(account) = cache_check_account(settings) else {
        return streams;
    };
    let mut hashes: Vec<String> = Vec::new();
    for hash in streams
        .iter()
        .filter(|stream| !is_final(state_of(stream)))
        .filter_map(local_availability_hash)
    {
        if !hashes.contains(&hash) {
            hashes.push(hash);
        }
    }
    if hashes.is_empty() {
        return streams;
    }
    let Some(cached) = (LocalDebridService { apis })
        .check_cached(&account, &hashes)
        .await
    else {
        return streams
            .into_iter()
            .map(|mut stream| {
                if local_availability_hash(&stream).is_some() {
                    stream.debrid_cache_status = Some(status(&account, StreamDebridCacheState::Unknown));
                }
                stream
            })
            .collect();
    };
    streams
        .into_iter()
        .map(|mut stream| {
            let Some(hash) = local_availability_hash(&stream) else {
                return stream;
            };
            if is_final(state_of(&stream)) {
                return stream;
            }
            let item = cached.get(&hash);
            stream.debrid_cache_status = Some(StreamDebridCacheStatus {
                state: if item.is_some() {
                    StreamDebridCacheState::Cached
                } else {
                    StreamDebridCacheState::NotCached
                },
                cached_name: item.and_then(|item| item.name.clone()),
                cached_size: item.and_then(|item| item.size),
                ..status(&account, StreamDebridCacheState::Unknown)
            });
            stream
        })
        .collect()
}

/// `withDebridAvailability`: one addon's results checked once when the addon answers.
pub async fn with_debrid_availability(
    streams: Vec<StreamItem>,
    settings: &DebridSettings,
    apis: &DebridProviderApis,
) -> Vec<StreamItem> {
    if streams.is_empty() || !has_pending_cache_check(&streams, settings) {
        return streams;
    }
    let checking = mark_checking(streams, settings);
    annotate_cached_availability(checking, settings, apis).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::debrid::models::TORBOX_ID;

    fn torrent(hash: &str, addon_id: &str) -> StreamItem {
        StreamItem {
            info_hash: Some(hash.into()),
            addon_id: addon_id.into(),
            ..StreamItem::default()
        }
    }

    fn settings() -> DebridSettings {
        let mut settings = DebridSettings {
            enabled: true,
            ..DebridSettings::default()
        };
        settings.provider_api_keys.insert(TORBOX_ID.into(), "key".into());
        settings
    }

    #[test]
    fn only_installed_addon_torrents_are_checked() {
        let installed = torrent(" ABC ", "addon:test:https://a");
        let builtin = torrent("def", "debrid:torbox");
        assert_eq!(local_availability_hash(&installed).as_deref(), Some("abc"));
        assert_eq!(local_availability_hash(&builtin), None);
        assert!(has_pending_cache_check(
            std::slice::from_ref(&installed),
            &settings()
        ));
        assert!(!has_pending_cache_check(
            std::slice::from_ref(&installed),
            &DebridSettings::default()
        ));
        let marked = mark_checking(vec![installed, builtin], &settings());
        assert_eq!(state_of(&marked[0]), Some(StreamDebridCacheState::Checking));
        assert_eq!(
            marked[0].debrid_cache_status.as_ref().unwrap().provider_id,
            TORBOX_ID
        );
        assert_eq!(state_of(&marked[1]), None);
    }
}
