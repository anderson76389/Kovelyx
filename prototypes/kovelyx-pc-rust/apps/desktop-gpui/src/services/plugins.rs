//! The profile's installed plugin providers as stream sources (`PluginRepository.executeScraper`).
//! The repositories they come from are the release's own code (`nuvio-gpui-tracking`).
use super::{Data, Result, err};
use nuvio_core::{
    plugins::{
        PluginRuntimeResult, PluginScraper, PluginsUiState, StoredPluginsState, js_plugin_media_type,
        normalize_plugin_type, plugin_content_id, stored_plugin_state_key,
    },
    streams::{StreamBehaviorHints, StreamItem, StreamProxyHeaders, StreamSubtitle, normalize_stream_type},
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

/// `PluginProviderGroup`: the providers shown under one name.
#[derive(Clone)]
pub(super) struct Group {
    pub id: String,
    pub name: String,
    pub scrapers: Vec<Arc<PluginScraper>>,
}

fn code_key(profile: i32, scraper: &str) -> String {
    use std::fmt::Write;
    let mut key = format!("scraper_code_{profile}_");
    for byte in Sha256::digest(scraper.as_bytes()) {
        let _ = write!(key, "{byte:02x}");
    }
    key
}

/// The host of a repository that has no name of its own.
fn repository_label(manifest_url: &str) -> String {
    let plain = manifest_url.split('?').next().unwrap_or(manifest_url);
    let rest = plain.split_once("://").map_or(plain, |(_, rest)| rest);
    let host = rest.split('/').next().unwrap_or_default();
    if host.is_empty() {
        plain.to_owned()
    } else {
        host.to_owned()
    }
}

/// `toPluginProviderGroups`: one group per provider, or per repository when the profile asks so.
fn groups(state: &PluginsUiState, kind: &str) -> Vec<Group> {
    if !nuvio_core::app_feature_policy::DESKTOP.plugins_enabled {
        return Vec::new();
    }
    let scrapers = state.enabled_scrapers_for_type(kind);
    if !state.group_streams_by_repository {
        return scrapers
            .into_iter()
            .map(|scraper| Group {
                id: format!("plugin:{}", scraper.id),
                name: scraper.name.clone(),
                scrapers: vec![Arc::new(scraper)],
            })
            .collect();
    }
    let mut repositories: Vec<(String, Vec<PluginScraper>)> = Vec::new();
    for scraper in scrapers {
        match repositories
            .iter_mut()
            .find(|(url, _)| *url == scraper.repository_url)
        {
            Some((_, list)) => list.push(scraper),
            None => repositories.push((scraper.repository_url.clone(), vec![scraper])),
        }
    }
    let mut groups: Vec<_> = repositories
        .into_iter()
        .map(|(url, mut scrapers)| {
            scrapers.sort_by_cached_key(|scraper| scraper.name.to_lowercase());
            let name = state
                .repositories
                .iter()
                .find(|repository| repository.manifest_url == url)
                .map(|repository| repository.name.trim().to_owned())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| repository_label(&url));
            Group {
                id: format!("plugin-repo:{}", url.to_lowercase()),
                name,
                scrapers: scrapers.into_iter().map(Arc::new).collect(),
            }
        })
        .collect();
    groups.sort_by_cached_key(|group| group.name.to_lowercase());
    groups
}

/// `PluginRuntimeResult.toStreamItem`.
fn stream(result: PluginRuntimeResult, scraper: &PluginScraper, group: &Group) -> StreamItem {
    let details: Vec<_> = [&result.quality, &result.size, &result.language]
        .into_iter()
        .filter_map(|part| part.as_deref().map(str::trim).filter(|part| !part.is_empty()))
        .collect();
    let headers: BTreeMap<_, _> = result
        .headers
        .into_iter()
        .flatten()
        .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .filter(|(name, value)| !name.is_empty() && !value.is_empty() && !name.eq_ignore_ascii_case("range"))
        .collect();
    StreamItem {
        name: Some(result.name.unwrap_or(result.title)),
        description: (!details.is_empty()).then(|| details.join(" • ")),
        url: Some(result.url),
        info_hash: result.info_hash,
        source_name: Some(scraper.name.clone()),
        addon_name: group.name.clone(),
        addon_id: group.id.clone(),
        addon_logo: scraper
            .logo
            .as_deref()
            .map(str::trim)
            .filter(|logo| !logo.is_empty())
            .map(str::to_owned),
        stream_type: normalize_stream_type(result.kind.as_deref()),
        behavior_hints: StreamBehaviorHints {
            not_web_ready: !headers.is_empty(),
            proxy_headers: (!headers.is_empty()).then_some(StreamProxyHeaders {
                request: Some(headers),
                response: None,
            }),
            clear_keys: result.clear_keys,
            ..Default::default()
        },
        external_subtitles: result
            .subtitles
            .into_iter()
            .flatten()
            .map(|subtitle| StreamSubtitle {
                url: subtitle.url,
                language: subtitle.language,
                name: subtitle.name,
                headers: subtitle.headers,
            })
            .collect(),
        ..Default::default()
    }
}

/// `sortedForGroupedDisplay`: a provider's results together, whichever answered first.
pub(super) fn sorted(mut streams: Vec<StreamItem>) -> Vec<StreamItem> {
    streams.sort_by_cached_key(|stream| {
        let lower = |text: Option<&str>| text.unwrap_or_default().to_lowercase();
        (
            lower(stream.source_name.as_deref()),
            stream
                .name
                .as_deref()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or("Stream")
                .to_lowercase(),
            lower(stream.description.as_deref()),
        )
    });
    streams
}

impl Data {
    /// The repositories of the profile, or those of the first one where it uses them.
    pub(crate) fn plugin_repositories(&self) -> nuvio_gpui_tracking::Plugins<'_> {
        self.tracking().plugins(self.plugin_profile)
    }

    /// The enabled providers for a media type, with the code they were installed with.
    pub(super) fn plugin_groups(&self, kind: &str) -> Result<Vec<Group>> {
        Ok(self
            .plugins()?
            .map_or_else(Vec::new, |state| groups(&state, kind)))
    }

    /// The providers the user enabled, by name.
    pub(crate) fn enabled_plugin_names(&self) -> Vec<String> {
        let scrapers = self.plugins().ok().flatten().map(|state| state.scrapers);
        let enabled = scrapers.into_iter().flatten().filter(|scraper| scraper.enabled);
        enabled.map(|scraper| scraper.name).collect()
    }

    fn plugins(&self) -> Result<Option<PluginsUiState>> {
        let owner = self.plugin_profile;
        let Some(stored) = self
            .db
            .get_setting(&stored_plugin_state_key(owner))
            .map_err(err)?
            .and_then(|raw| serde_json::from_str::<StoredPluginsState>(raw.trim()).ok())
        else {
            return Ok(None);
        };
        let (state, _) = PluginsUiState::restore(Some(stored), |scraper| {
            self.db.get_setting(&code_key(owner, scraper)).ok().flatten()
        });
        Ok(Some(state))
    }

    /// `PluginRepository.executeScraper`: one provider's results for a title or episode.
    pub(super) async fn run_plugin(
        &self,
        group: &Group,
        scraper: &PluginScraper,
        kind: &str,
        video: &str,
        numbers: (Option<i32>, Option<i32>),
    ) -> Vec<StreamItem> {
        let (season, episode) = numbers;
        let content = plugin_content_id(video, season, episode);
        let media = js_plugin_media_type(
            &normalize_plugin_type(kind),
            &scraper.supported_types,
            season,
            episode,
        );
        let (tmdb, key) = self.plugin_title_id(&content, kind).await;
        let settings = self.db.get_setting(&format!("settings_{}", scraper.id));
        nuvio_engines::plugins::execute_plugin(
            scraper.code.clone(),
            tmdb,
            media,
            season,
            episode,
            scraper.id.clone(),
            settings.ok().flatten(),
            Some(key),
        )
        .await
        .into_iter()
        .map(|result| stream(result, scraper, group))
        .collect()
    }
}

/// A repository on this computer with one provider, for its port.
#[cfg(test)]
pub(crate) fn fixture_repository() -> u16 {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut line = String::new();
            let _ = BufReader::new(&stream).read_line(&mut line);
            let body = if line.contains("manifest.json") {
                r#"{"name": "Demo", "version": "1.2", "scrapers": [{"id": "demo", "name": "Demo provider",
                    "version": "3", "filename": "demo.js", "supportedTypes": ["movie"], "enabled": true,
                    "hasSettings": true}]}"#
            } else {
                r#"module.exports.getStreams = async (id) => [{ title: "Film " + id, url: "https://media.example.invalid/a.mp4" }];
                   module.exports.onSettings = async () => [{ type: "text", key: "host", label: "Host" }];"#
            };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    port
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_gpui_tracking::AddPluginRepositoryResult as Added;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_repository_is_added_tested_switched_off_and_removed() {
        let port = fixture_repository();
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let mut data = crate::services::library::test_profile_data(db, 2).unwrap();
        // This profile uses the repositories of the first one.
        data.plugin_profile = 1;
        let plugins = data.plugin_repositories();
        let address = format!("http://127.0.0.1:{port}");
        assert!(matches!(plugins.add(&address).await, Ok(Added::Success(one)) if one.name == "Demo"));
        let again = plugins.add(&format!("{address}/manifest.json")).await;
        assert!(matches!(again, Ok(Added::Error(why)) if why == "plugins_repository_already_installed"));
        assert_eq!(data.enabled_plugin_names(), ["Demo provider"]);
        let state = plugins.now().await.unwrap();
        let id = state.scrapers[0].id.clone();
        assert!(state.scrapers[0].has_settings);
        assert_eq!(plugins.test(&id).await.unwrap()[0].title, "Film 603");
        assert!(plugins.layout(&id).await.unwrap().unwrap().contains("Host"));
        plugins.save_settings(&id, r#"{"host":"here"}"#.into()).unwrap();
        assert_eq!(plugins.settings(&id).unwrap().unwrap(), r#"{"host":"here"}"#);
        let state = plugins.enable_provider(&id, false).await.unwrap();
        assert!(!state.scrapers[0].enabled && data.enabled_plugin_names().is_empty());
        let state = plugins.remove(&state.repositories[0].manifest_url).await.unwrap();
        assert!(state.repositories.is_empty() && state.scrapers.is_empty());
        assert!(data.db.get_setting("plugins_state_2").unwrap().is_none());
    }
}
