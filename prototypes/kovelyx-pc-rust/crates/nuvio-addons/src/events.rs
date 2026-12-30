//! Port of `AddonEvents.kt` (`AddonEventDispatcher`, `AddonPlayerAction`, `AddonLibraryAction`)
//! at `upstream/Dev` @ `3bc13a527`.

use crate::transport::{encode_path_segment, resource_url};
use nuvio_core::addons::AddonManifest;
use nuvio_net::HttpClient;
use std::collections::HashSet;
use std::time::Duration;

pub const ADDON_PLAYER_RESOURCE: &str = "player";
pub const ADDON_LIBRARY_RESOURCE: &str = "library";
pub const LIBRARY_EVENT_VIDEOS_CHUNK_SIZE: usize = 100;
const EVENT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddonPlayerAction {
    Start,
    Pause,
    Stop,
}

impl AddonPlayerAction {
    pub fn wire_value(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Pause => "pause",
            Self::Stop => "stop",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddonLibraryAction {
    LibraryAdd,
    LibraryRemove,
    Watched,
    Unwatched,
}

impl AddonLibraryAction {
    pub fn wire_value(self) -> &'static str {
        match self {
            Self::LibraryAdd => "libraryAdd",
            Self::LibraryRemove => "libraryRemove",
            Self::Watched => "watched",
            Self::Unwatched => "unwatched",
        }
    }
}

/// Splits non-empty, deduplicated video IDs into chunks of 100 (`libraryVideoIdChunks`).
pub fn library_video_id_chunks(video_ids: &[String]) -> Vec<Vec<String>> {
    let mut seen = HashSet::new();
    let unique: Vec<String> = video_ids
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .filter(|s| seen.insert((*s).to_string()))
        .map(ToString::to_string)
        .collect();
    unique
        .chunks(LIBRARY_EVENT_VIDEOS_CHUNK_SIZE)
        .map(|c| c.to_vec())
        .collect()
}

/// Builds a Stremio addon event URL (`/{resource}/{type}/{id}/{k=v&...}.json`).
pub fn build_addon_event_url(
    manifest_url: &str,
    resource: &str,
    kind: &str,
    id: &str,
    extra: &[(&str, String)],
) -> String {
    if extra.is_empty() {
        return resource_url(manifest_url, resource, kind, id, None);
    }
    let extra_segment = extra
        .iter()
        .map(|(k, v)| format!("{}={}", encode_path_segment(k), encode_path_segment(v)))
        .collect::<Vec<_>>()
        .join("&");
    resource_url(manifest_url, resource, kind, id, Some(&extra_segment))
}

/// Resolves all target event URLs across enabled addon manifests supporting `(resource, kind, id)`.
pub fn matching_event_urls(
    manifests: &[(String, AddonManifest)],
    resource: &str,
    kind: &str,
    id: &str,
    extra: &[(&str, String)],
) -> Vec<String> {
    if kind.trim().is_empty() || id.trim().is_empty() {
        return Vec::new();
    }
    let mut seen_urls = HashSet::new();
    let mut urls = Vec::new();
    for (manifest_url, manifest) in manifests {
        if !manifest.supports_resource(resource, kind, id) {
            continue;
        }
        if !seen_urls.insert(manifest_url.clone()) {
            continue;
        }
        urls.push(build_addon_event_url(manifest_url, resource, kind, id, extra));
    }
    urls
}

/// Sends event URLs best-effort (`GET`, `Cache-Control: no-cache`, 10 s timeout).
pub async fn send_event_urls(http: &HttpClient, urls: &[String]) {
    let headers = vec![("Cache-Control".to_string(), "no-cache".to_string())];
    for url in urls {
        let _ = http.request("GET", url, &headers, None, EVENT_TIMEOUT).await;
    }
}

/// One player event to dispatch: the target `(contentType, videoId)` and the action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddonPlayerEvent {
    pub content_type: String,
    pub video_id: String,
    pub action: AddonPlayerAction,
}

/// `PlayerScreenRuntime.emitAddonPlayerEvent` / `resendAddonPlayerStateAfterSeek` state: the
/// target of the last start/pause and the action last sent to it.
#[derive(Debug, Default)]
pub struct AddonPlayerEventState {
    active_target: Option<(String, String)>,
    last_action: Option<AddonPlayerAction>,
}

impl AddonPlayerEventState {
    /// The action `resendAddonPlayerStateAfterSeek` sends again after a seek, if any.
    pub fn last_action(&self) -> Option<AddonPlayerAction> {
        self.last_action
    }

    /// `emitAddonPlayerEvent`: the dispatches `action` on `(content_type, video_id)` causes.
    /// A stop needs an active target and clears it; any other action stops a different active
    /// target first, and a pause with no active target is dropped.
    pub fn apply(
        &mut self,
        action: AddonPlayerAction,
        content_type: &str,
        video_id: &str,
    ) -> Vec<AddonPlayerEvent> {
        if action == AddonPlayerAction::Stop {
            let Some(active) = self.active_target.take() else {
                return Vec::new();
            };
            self.last_action = None;
            return vec![AddonPlayerEvent {
                content_type: active.0,
                video_id: active.1,
                action: AddonPlayerAction::Stop,
            }];
        }
        let mut events = Vec::new();
        let target_changed = self
            .active_target
            .as_ref()
            .is_some_and(|active| active.0 != content_type || active.1 != video_id);
        if target_changed {
            let previous = self.active_target.take().expect("active target");
            self.last_action = None;
            events.push(AddonPlayerEvent {
                content_type: previous.0,
                video_id: previous.1,
                action: AddonPlayerAction::Stop,
            });
        }
        if action == AddonPlayerAction::Pause && self.active_target.is_none() {
            return events;
        }
        self.active_target = Some((content_type.to_string(), video_id.to_string()));
        self.last_action = Some(action);
        events.push(AddonPlayerEvent {
            content_type: content_type.to_string(),
            video_id: video_id.to_string(),
            action,
        });
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::parse_manifest;
    use nuvio_net::NetConfig;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn builds_event_urls_and_chunks_video_ids() {
        let url = build_addon_event_url(
            "https://example.test/manifest.json?token=abc",
            ADDON_PLAYER_RESOURCE,
            "movie",
            "tt0133093",
            &[
                ("action", "start".into()),
                ("currentTime", "15000".into()),
                ("duration", "3600000".into()),
            ],
        );
        assert_eq!(
            url,
            "https://example.test/player/movie/tt0133093/action=start&currentTime=15000&duration=3600000.json?token=abc"
        );

        let ids: Vec<String> = (0..105).map(|i| format!("tt1:1:{i}")).collect();
        let chunks = library_video_id_chunks(&ids);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].len(), 100);
        assert_eq!(chunks[1].len(), 5);
    }

    #[tokio::test]
    async fn dispatches_library_event_to_supporting_addon() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("GET /library/movie/tt0133093/action=watched.json "));
            assert!(req.to_ascii_lowercase().contains("cache-control: no-cache"));
            let resp = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
            socket.write_all(resp.as_bytes()).await.unwrap();
        });

        let manifest_url = format!("http://{addr}/manifest.json");
        let manifest = parse_manifest(
            &manifest_url,
            r#"{"id":"ev.addon","version":"1.0.0","name":"Events","resources":["library"],"types":["movie"],"idPrefixes":["tt"],"catalogs":[]}"#,
        )
        .unwrap();
        let urls = matching_event_urls(
            &[(manifest_url, manifest)],
            ADDON_LIBRARY_RESOURCE,
            "movie",
            "tt0133093",
            &[("action", AddonLibraryAction::Watched.wire_value().into())],
        );
        assert_eq!(urls.len(), 1);
        let http = HttpClient::new(NetConfig::default()).unwrap();
        send_event_urls(&http, &urls).await;
        server.await.unwrap();
    }

    #[test]
    fn addon_player_event_state_matches_emit_addon_player_event() {
        // A stop or pause with no active target sends nothing.
        let mut state = AddonPlayerEventState::default();
        assert!(state.apply(AddonPlayerAction::Stop, "movie", "tt1").is_empty());
        assert!(state.apply(AddonPlayerAction::Pause, "movie", "tt1").is_empty());
        assert_eq!(state.last_action(), None);

        // Start then pause on the same target.
        let start = state.apply(AddonPlayerAction::Start, "movie", "tt1");
        assert_eq!(start.len(), 1);
        assert_eq!(start[0].action, AddonPlayerAction::Start);
        assert_eq!(state.last_action(), Some(AddonPlayerAction::Start));
        let pause = state.apply(AddonPlayerAction::Pause, "movie", "tt1");
        assert_eq!(pause.len(), 1);
        assert_eq!(pause[0].action, AddonPlayerAction::Pause);
        assert_eq!(state.last_action(), Some(AddonPlayerAction::Pause));

        // A start on another target stops the active one first.
        let moved = state.apply(AddonPlayerAction::Start, "series", "tt2:1:2");
        assert_eq!(moved.len(), 2);
        assert_eq!(moved[0].action, AddonPlayerAction::Stop);
        assert_eq!(moved[0].video_id, "tt1");
        assert_eq!(moved[1].action, AddonPlayerAction::Start);
        assert_eq!(moved[1].video_id, "tt2:1:2");

        // A pause on another target stops the active one and sends no pause.
        let moved_pause = state.apply(AddonPlayerAction::Pause, "movie", "tt3");
        assert_eq!(moved_pause.len(), 1);
        assert_eq!(moved_pause[0].action, AddonPlayerAction::Stop);
        assert_eq!(moved_pause[0].video_id, "tt2:1:2");
        assert_eq!(state.last_action(), None);
        // The paused target is no longer active, so a second pause sends nothing.
        assert!(state.apply(AddonPlayerAction::Pause, "movie", "tt3").is_empty());

        // Stop clears the target and the last action.
        state.apply(AddonPlayerAction::Start, "movie", "tt4");
        let stop = state.apply(AddonPlayerAction::Stop, "movie", "tt4");
        assert_eq!(stop.len(), 1);
        assert_eq!(stop[0].action, AddonPlayerAction::Stop);
        assert_eq!(state.last_action(), None);
        assert!(state.apply(AddonPlayerAction::Stop, "movie", "tt4").is_empty());
    }
}
