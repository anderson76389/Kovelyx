use crate::api::ApiState;
use nuvio_core::meta::{MetaDetails, MetaPreview, MoreLikeThisSource as Source};
use nuvio_trackers::related::{
    kind, simkl_items, simkl_param, simkl_target, trakt_direct, trakt_items, trakt_search,
};
use nuvio_trackers::simkl::api::{SimklApiRequest, SimklHttpMethod, encode_url_parameter};
use nuvio_trackers::tracking::{MoreLikeThisSource as Preference, SimklAnimeIdPreference};
use nuvio_trackers::trakt_ids::parse_trakt_content_ids;
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Cache(Mutex<HashMap<String, (Instant, Vec<MetaPreview>)>>);

const RELATED_CACHE_TTL: Duration = Duration::from_secs(600);

impl Cache {
    fn get(&self, key: &str) -> Option<Vec<MetaPreview>> {
        let mut entries = self.0.lock().ok()?;
        entries.retain(|_, (time, _)| time.elapsed() <= RELATED_CACHE_TTL);
        entries.get(key).map(|(_, items)| items.clone())
    }

    fn store(&self, key: String, items: Vec<MetaPreview>) -> Vec<MetaPreview> {
        if let Ok(mut entries) = self.0.lock() {
            entries.retain(|_, (time, _)| time.elapsed() <= RELATED_CACHE_TTL);
            entries.insert(key, (Instant::now(), items.clone()));
        }
        items
    }

    pub(crate) fn memory_stats(&self) -> (usize, usize) {
        let Ok(entries) = self.0.lock() else {
            return (0, 0);
        };
        let bytes = entries
            .iter()
            .map(|(key, (_, items))| {
                key.len() + 32 + serde_json::to_vec(items).map(|value| value.len()).unwrap_or(0)
            })
            .sum();
        (entries.len(), bytes)
    }
}

/// `applyMoreLikeThisSource`: the rail of the selected source, before `withUnreleasedFilter`
/// (`ApiState::with_unreleased_filter` applies it when the page is shown).
pub(crate) async fn apply(api: &ApiState, mut meta: MetaDetails, requested: &str, id: &str) -> MetaDetails {
    let settings = crate::tracking::load_settings(api);
    let requested_kind = kind(requested);
    let kind = kind(&meta.kind).or(requested_kind);
    let profile = api.profile();
    let (source, items) = match (settings.more_like_this_source, kind) {
        (Preference::Simkl, Some(kind)) if crate::simkl::is_connected(api) => {
            let hint = if meta.kind.trim().eq_ignore_ascii_case("anime") {
                "anime"
            } else {
                kind
            };
            (
                Source::Simkl,
                simkl(api, &meta, id, hint, settings.simkl_anime_id_preference).await,
            )
        }
        (Preference::Trakt, Some(kind)) if crate::trakt::is_connected(api) => {
            (Source::Trakt, trakt(api, &meta, id, kind, requested_kind).await)
        }
        _ => {
            let tmdb = crate::tmdb::load(api);
            (
                Source::Tmdb,
                (tmdb.enabled && tmdb.use_more_like_this).then(|| std::mem::take(&mut meta.more_like_this)),
            )
        }
    };
    meta.more_like_this = items.filter(|_| api.profile() == profile).unwrap_or_default();
    meta.more_like_this_source = (!meta.more_like_this.is_empty()).then_some(source);
    meta
}

async fn trakt(
    api: &ApiState,
    meta: &MetaDetails,
    id: &str,
    kind: &str,
    requested_kind: Option<&str>,
) -> Option<Vec<MetaPreview>> {
    let (client, token) = crate::trakt::authorized_client(api).await?;
    let get = async |path: String| -> Option<Value> {
        let response = client
            .send_raw(api.addon_client().http(), &token, "GET", &path, 8 * 1024 * 1024)
            .await
            .ok()?;
        if response.status == 404 {
            return Some(Value::Array(Vec::new()));
        }
        if !(200..300).contains(&response.status) {
            return None;
        }
        serde_json::from_str(&response.body).ok()
    };
    let target = if let Some(direct) = trakt_direct(&meta.id).or_else(|| trakt_direct(id)) {
        direct
    } else {
        let candidate = [meta.id.as_str(), id].into_iter().find_map(|raw| {
            parse_trakt_content_ids(raw).tmdb.or_else(|| {
                let mut parts = raw.trim().split([':', '/']);
                parts.next()?.eq_ignore_ascii_case("tmdb").then_some(())?;
                parts.next()?.parse().ok()
            })
        });
        let tmdb = if let Some(value) = candidate {
            value
        } else {
            let settings = crate::tmdb::load(api);
            let key = settings.effective_api_key(crate::tmdb::bundled_api_key());
            let service = nuvio_metadata::tmdb::TmdbService::new(api.addon_client().http().clone());
            let mut found = None;
            for raw in [meta.id.as_str(), id] {
                let fallback_kind = if raw == meta.id {
                    meta.kind.as_str()
                } else {
                    requested_kind.unwrap_or(meta.kind.as_str())
                };
                if let Some(value) = service.ensure_tmdb_id(key, raw, fallback_kind, None).await {
                    found = value.parse::<i64>().ok();
                    if found.is_some() {
                        break;
                    }
                }
            }
            found?
        };
        let rows = get(format!("/search/tmdb/{tmdb}?type={kind}&page=1&limit=20")).await?;
        trakt_search(&rows, kind)?
    };
    let key = format!("trakt:{}:{kind}:{target}", api.profile());
    if let Some(items) = api.related.get(&key) {
        return Some(items);
    }
    let target = encode_url_parameter(&target);
    let rows = get(format!(
        "/{kind}s/{target}/related?extended=full%2Cimages&page=1&limit=20"
    ))
    .await?;
    Some(api.related.store(key, trakt_items(&rows, kind)))
}

async fn simkl(
    api: &ApiState,
    meta: &MetaDetails,
    id: &str,
    hint: &str,
    preference: SimklAnimeIdPreference,
) -> Option<Vec<MetaPreview>> {
    let param = simkl_param(&meta.id)
        .or_else(|| {
            meta.imdb_id
                .as_ref()
                .filter(|value| !value.trim().is_empty())
                .map(|value| ("imdb".into(), value.clone()))
        })
        .or_else(|| simkl_param(id))?;
    let client = crate::simkl::related_client(api);
    let get = async |path: String, query: Vec<(String, String)>| -> Option<Value> {
        let mut request = SimklApiRequest::new(SimklHttpMethod::Get, path);
        request.requires_authentication = false;
        request.query = query;
        let result = client.execute(&request).await.ok()?;
        if !(200..300).contains(&result.status) {
            return None;
        }
        serde_json::from_str(&result.body).ok()
    };
    let key = format!("simkl:{hint}:{preference:?}:{}:{}", param.0, param.1);
    if let Some(items) = api.related.get(&key) {
        return Some(items);
    }
    let search = get("/search/id".into(), vec![param]).await?;
    let path = simkl_target(&search, hint)?;
    let detail = get(path, vec![]).await?;
    Some(api.related.store(key, simkl_items(&detail, preference)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_evicts_expired_entries_on_write() {
        let cache = Cache::default();
        cache.0.lock().unwrap().insert(
            "old".to_string(),
            (
                Instant::now() - RELATED_CACHE_TTL - Duration::from_secs(1),
                Vec::new(),
            ),
        );
        cache.store("new".to_string(), Vec::new());
        let entries = cache.0.lock().unwrap();
        assert!(!entries.contains_key("old"));
        assert!(entries.contains_key("new"));
    }
}
