//! `ServerMatcherTest.kt` + `ServerTitleLookupTest.kt` (shared lookup test is covered with
//! `ServerStreams` in the streams/UI slice).

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use nuvio_core::addons::{AddonManifest, AddonResource};
use nuvio_core::meta::{MetaDetails, MetaPreview};
use nuvio_core::streams::{StreamItem, StreamServerItemRef, StreamServerTarget};
use nuvio_engines::servers::matcher::LibraryIndex;
use nuvio_engines::servers::models::{
    ServerCandidate, ServerCapability, ServerConnection, ServerEpisode, ServerError, ServerFailure,
    ServerIndexEntry, ServerItemRef, ServerLibrary, ServerMediaKind, ServerPage, ServerPlayMethod,
    ServerPlaybackEvent, ServerPlaybackEventType, ServerPlaybackRequest, ServerPlaybackSession,
    ServerPlaybackTarget, ServerTitle, ServerTitleQuery, ServerUserState,
};
use nuvio_engines::servers::provider::ServerProvider;
use nuvio_net::{HttpClient, ImageCache, NetConfig};
use nuvio_storage::Database;
use nuvio_trackers::WatchedItem;
use nuvio_trackers::tracking_media::TrackingExternalIds;

use super::*;
use crate::servers::{
    connection as load_connection, register_test_provider, reset_test_runtime, set_catalog_metadata,
    set_enabled, set_import_watch_state, set_library_selected, store_connection, test_lock,
};

type TitleLookupFn = Arc<
    dyn Fn(
            ServerLibrary,
            ServerTitleQuery,
        ) -> BoxFuture<'static, Result<Option<Vec<ServerIndexEntry>>, ServerError>>
        + Send
        + Sync,
>;

struct FakeProvider {
    indexed_ids: Mutex<HashMap<String, TrackingExternalIds>>,
    index_requests: AtomicUsize,
    title_lookup: Option<TitleLookupFn>,
    title_queries: Mutex<Vec<ServerTitleQuery>>,
    episodes: Mutex<HashMap<(i32, i32), ServerEpisode>>,
    transcodes: AtomicBool,
    played_changes: Mutex<Vec<(String, bool)>>,
    failing_played: Mutex<std::collections::HashSet<String>>,
    user_states: Mutex<HashMap<String, Vec<ServerUserState>>>,
    reported: Mutex<Vec<ServerPlaybackEventType>>,
    details_requests: Mutex<Vec<String>>,
    search_items: Mutex<Vec<ServerTitle>>,
    searches: Mutex<Vec<(ServerMediaKind, Vec<String>)>>,
    failing_libraries: Mutex<std::collections::HashSet<String>>,
    cancelled_libraries: Mutex<std::collections::HashSet<String>>,
}

impl Default for FakeProvider {
    fn default() -> Self {
        Self {
            indexed_ids: Mutex::new(HashMap::new()),
            index_requests: AtomicUsize::new(0),
            title_lookup: None,
            title_queries: Mutex::new(Vec::new()),
            episodes: Mutex::new(HashMap::new()),
            transcodes: AtomicBool::new(false),
            played_changes: Mutex::new(Vec::new()),
            failing_played: Mutex::new(std::collections::HashSet::new()),
            user_states: Mutex::new(HashMap::new()),
            reported: Mutex::new(Vec::new()),
            details_requests: Mutex::new(Vec::new()),
            search_items: Mutex::new(Vec::new()),
            searches: Mutex::new(Vec::new()),
            failing_libraries: Mutex::new(std::collections::HashSet::new()),
            cancelled_libraries: Mutex::new(std::collections::HashSet::new()),
        }
    }
}

impl FakeProvider {
    fn with_title_lookup(mut self, lookup: TitleLookupFn) -> Self {
        self.title_lookup = Some(lookup);
        self
    }
    fn index_requests(&self) -> usize {
        self.index_requests.load(Ordering::SeqCst)
    }
    fn title_queries(&self) -> Vec<ServerTitleQuery> {
        self.title_queries.lock().unwrap().clone()
    }
}

impl ServerProvider for FakeProvider {
    fn id(&self) -> &'static str {
        "fake"
    }
    fn display_name(&self) -> &'static str {
        "Fake"
    }
    fn capabilities(&self) -> &'static [ServerCapability] {
        static CAPS: &[ServerCapability] = &[
            ServerCapability::Search,
            ServerCapability::ExternalIdLookup,
            ServerCapability::UserStateRead,
            ServerCapability::UserStateWrite,
        ];
        CAPS
    }
    fn minimum_version(&self) -> &'static str {
        "1.0"
    }
    fn lookup_title<'a>(
        &'a self,
        _session: &'a nuvio_engines::servers::models::ServerSession,
        library: &'a ServerLibrary,
        query: ServerTitleQuery,
    ) -> BoxFuture<'a, Result<Option<Vec<ServerIndexEntry>>, ServerError>> {
        Box::pin(async move {
            self.title_queries.lock().unwrap().push(query.clone());
            let Some(lookup) = &self.title_lookup else {
                return Ok(None);
            };
            lookup(library.clone(), query).await
        })
    }
    fn external_id_index<'a>(
        &'a self,
        _session: &'a nuvio_engines::servers::models::ServerSession,
        library: &'a ServerLibrary,
        start: usize,
        limit: usize,
    ) -> BoxFuture<'a, Result<ServerPage<ServerIndexEntry>, ServerError>> {
        Box::pin(async move {
            self.index_requests.fetch_add(1, Ordering::SeqCst);
            let entries: Vec<ServerIndexEntry> = self
                .indexed_ids
                .lock()
                .unwrap()
                .iter()
                .filter(|(item_id, _)| (**item_id == "500") == (library.kind == ServerMediaKind::Series))
                .map(|(item_id, ids)| ServerIndexEntry {
                    item_id: item_id.clone(),
                    ids: ids.clone(),
                    year: None,
                })
                .collect();
            Ok(ServerPage {
                total_count: Some(entries.len() as i64),
                items: entries.into_iter().skip(start).take(limit).collect(),
            })
        })
    }
    fn find_episode<'a>(
        &'a self,
        _session: &'a nuvio_engines::servers::models::ServerSession,
        _series_item_id: &'a str,
        season: i32,
        episode: i32,
    ) -> BoxFuture<'a, Result<Option<ServerEpisode>, ServerError>> {
        Box::pin(async move { Ok(self.episodes.lock().unwrap().get(&(season, episode)).cloned()) })
    }
    fn library_page<'a>(
        &'a self,
        session: &'a nuvio_engines::servers::models::ServerSession,
        library: &'a ServerLibrary,
        start: usize,
        limit: usize,
    ) -> BoxFuture<'a, Result<ServerPage<ServerTitle>, ServerError>> {
        Box::pin(async move {
            if self.cancelled_libraries.lock().unwrap().contains(&library.id) {
                return Err(ServerError::Cancelled);
            }
            if self.failing_libraries.lock().unwrap().contains(&library.id) {
                return Err(ServerError::Failure(ServerFailure::Unreachable));
            }
            let items = (start..(start + limit).min(120))
                .map(|index| ServerTitle {
                    preview: nuvio_core::meta::MetaPreview {
                        id: format!("srv1:{}:{}", session.connection.id, index),
                        kind: "movie".into(),
                        name: format!("Item {index}"),
                        ..Default::default()
                    },
                    external_ids: self
                        .indexed_ids
                        .lock()
                        .unwrap()
                        .get(&index.to_string())
                        .cloned()
                        .unwrap_or_default(),
                })
                .collect();
            Ok(ServerPage {
                items,
                total_count: Some(120),
            })
        })
    }
    fn collection_page<'a>(
        &'a self,
        session: &'a nuvio_engines::servers::models::ServerSession,
        _collection_id: &'a str,
        start: usize,
        limit: usize,
    ) -> BoxFuture<'a, Result<ServerPage<ServerTitle>, ServerError>> {
        Box::pin(async move {
            let all = vec![
                ServerTitle {
                    preview: MetaPreview {
                        id: format!("srv1:{}:c1", session.connection.id),
                        kind: "movie".into(),
                        name: "Collection Movie".into(),
                        ..Default::default()
                    },
                    external_ids: TrackingExternalIds::default(),
                },
                ServerTitle {
                    preview: MetaPreview {
                        id: format!("srv1:{}:c2", session.connection.id),
                        kind: "series".into(),
                        name: "Collection Show".into(),
                        ..Default::default()
                    },
                    external_ids: TrackingExternalIds::default(),
                },
            ];
            Ok(ServerPage {
                items: all.into_iter().skip(start).take(limit).collect(),
                total_count: Some(2),
            })
        })
    }
    fn resume_items<'a>(
        &'a self,
        session: &'a nuvio_engines::servers::models::ServerSession,
        _limit: usize,
    ) -> BoxFuture<'a, Result<Vec<ServerTitle>, ServerError>> {
        Box::pin(async move {
            Ok(vec![ServerTitle {
                preview: nuvio_core::meta::MetaPreview {
                    id: format!("srv1:{}:7", session.connection.id),
                    kind: "movie".into(),
                    name: "Item 7".into(),
                    ..Default::default()
                },
                external_ids: TrackingExternalIds::default(),
            }])
        })
    }
    fn details<'a>(
        &'a self,
        session: &'a nuvio_engines::servers::models::ServerSession,
        item_id: &'a str,
    ) -> BoxFuture<'a, Result<nuvio_engines::servers::models::ServerItemDetails, ServerError>> {
        Box::pin(async move {
            self.details_requests.lock().unwrap().push(item_id.to_string());
            let video_id = format!("srv1:{}:901", session.connection.id);
            Ok(nuvio_engines::servers::models::ServerItemDetails {
                meta: nuvio_core::meta::MetaDetails {
                    id: format!("srv1:{}:{item_id}", session.connection.id),
                    kind: if item_id == "500" {
                        "series".into()
                    } else {
                        "movie".into()
                    },
                    name: format!("Item {item_id}"),
                    videos: if item_id == "500" {
                        vec![nuvio_core::meta::MetaVideo {
                            id: video_id,
                            title: "Pilot".into(),
                            season: Some(1),
                            episode: Some(1),
                            ..Default::default()
                        }]
                    } else {
                        Vec::new()
                    },
                    ..Default::default()
                },
                external_ids: self
                    .indexed_ids
                    .lock()
                    .unwrap()
                    .get(item_id)
                    .cloned()
                    .unwrap_or_default(),
                user_states: self
                    .user_states
                    .lock()
                    .unwrap()
                    .get(item_id)
                    .cloned()
                    .unwrap_or_default(),
            })
        })
    }
    fn candidates<'a>(
        &'a self,
        session: &'a nuvio_engines::servers::models::ServerSession,
        item_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ServerCandidate>, ServerError>> {
        Box::pin(async move {
            Ok(vec![ServerCandidate {
                target: ServerPlaybackTarget {
                    item: ServerItemRef {
                        connection_id: session.connection.id.clone(),
                        item_id: item_id.into(),
                    },
                    media_source_id: Some(format!("src-{item_id}")),
                },
                title: "Original".into(),
                description: None,
                filename: Some(format!("item-{item_id}.mkv")),
                size_bytes: None,
                media: Default::default(),
            }])
        })
    }
    fn prepare_playback<'a>(
        &'a self,
        _session: &'a nuvio_engines::servers::models::ServerSession,
        request: ServerPlaybackRequest,
    ) -> BoxFuture<'a, Result<ServerPlaybackSession, ServerError>> {
        Box::pin(async move {
            let mut headers = std::collections::BTreeMap::new();
            headers.insert("X-Test".into(), "1".into());
            let item_id = request.target.item.item_id.clone();
            let transcodes = self.transcodes.load(Ordering::SeqCst);
            let audio = request.audio_stream_index.unwrap_or(1);
            let subtitle = request.subtitle_stream_index;
            if transcodes {
                let subtitle_query = subtitle.map(|value| value.to_string()).unwrap_or_default();
                let mut audio_tracks = vec![
                    nuvio_engines::servers::models::ServerTrack {
                        index: 1,
                        label: "English".into(),
                        language: Some("eng".into()),
                        selected: audio == 1,
                    },
                    nuvio_engines::servers::models::ServerTrack {
                        index: 2,
                        label: "Japanese".into(),
                        language: Some("jpn".into()),
                        selected: audio == 2,
                    },
                ];
                if audio != 1 && audio != 2 {
                    audio_tracks.push(nuvio_engines::servers::models::ServerTrack {
                        index: audio,
                        label: format!("Track {audio}"),
                        language: None,
                        selected: true,
                    });
                }
                let burn_in = vec![nuvio_engines::servers::models::ServerTrack {
                    index: 3,
                    label: "English PGS".into(),
                    language: Some("eng".into()),
                    selected: subtitle == Some(3),
                }];
                Ok(ServerPlaybackSession {
                    target: request.target.clone(),
                    media_source_id: "transcode".into(),
                    url: format!(
                        "https://fake.example/{item_id}/master.m3u8?AudioStreamIndex={audio}&SubtitleStreamIndex={subtitle_query}"
                    ),
                    headers: headers.clone(),
                    subtitles: vec![nuvio_core::streams::StreamSubtitle {
                        url: "https://fake.example/subs.vtt".into(),
                        language: "eng".into(),
                        name: Some("English".into()),
                        headers: Some(headers),
                    }],
                    play_session_id: Some(format!("ps{audio}")),
                    play_method: ServerPlayMethod::Transcode,
                    audio_tracks,
                    burn_in_subtitles: burn_in,
                    transcode_reasons: Vec::new(),
                })
            } else {
                if !request.capabilities.allow_direct_play {
                    return Err(ServerError::Failure(ServerFailure::Unsupported));
                }
                Ok(ServerPlaybackSession {
                    target: request.target.clone(),
                    media_source_id: request.target.media_source_id.unwrap_or_else(|| "default".into()),
                    url: format!("https://fake.example/{item_id}"),
                    headers: headers.clone(),
                    subtitles: vec![nuvio_core::streams::StreamSubtitle {
                        url: "https://fake.example/subs.vtt".into(),
                        language: "eng".into(),
                        name: Some("English".into()),
                        headers: Some(headers),
                    }],
                    play_session_id: None,
                    play_method: ServerPlayMethod::DirectPlay,
                    audio_tracks: Vec::new(),
                    burn_in_subtitles: Vec::new(),
                    transcode_reasons: Vec::new(),
                })
            }
        })
    }
    fn report<'a>(
        &'a self,
        _session: &'a nuvio_engines::servers::models::ServerSession,
        _playback: &'a ServerPlaybackSession,
        event: ServerPlaybackEvent,
    ) -> BoxFuture<'a, Result<(), ServerError>> {
        Box::pin(async move {
            self.reported.lock().unwrap().push(event.event_type);
            Ok(())
        })
    }
    fn set_played<'a>(
        &'a self,
        _session: &'a nuvio_engines::servers::models::ServerSession,
        item_id: &'a str,
        played: bool,
    ) -> BoxFuture<'a, Result<(), ServerError>> {
        let item_id = item_id.to_string();
        Box::pin(async move {
            self.played_changes
                .lock()
                .unwrap()
                .push((item_id.clone(), played));
            if self.failing_played.lock().unwrap().contains(&item_id) {
                return Err(ServerError::Failure(ServerFailure::Failed));
            }
            Ok(())
        })
    }
    fn search<'a>(
        &'a self,
        _session: &'a nuvio_engines::servers::models::ServerSession,
        kind: ServerMediaKind,
        libraries: &'a [ServerLibrary],
        _query: &'a str,
        _limit: usize,
    ) -> BoxFuture<'a, Result<Vec<ServerTitle>, ServerError>> {
        Box::pin(async move {
            self.searches
                .lock()
                .unwrap()
                .push((kind, libraries.iter().map(|library| library.id.clone()).collect()));
            let failing = self.failing_libraries.lock().unwrap();
            if libraries.iter().any(|library| failing.contains(&library.id)) {
                return Err(ServerError::Failure(ServerFailure::Unreachable));
            }
            Ok(self.search_items.lock().unwrap().clone())
        })
    }
}

type TestFetch =
    Box<dyn Fn(String, String) -> BoxFuture<'static, Result<Option<MetaDetails>, ServerError>> + Send + Sync>;

fn api_state(root: &std::path::Path) -> Arc<ApiState> {
    let database = Arc::new(Database::open(&root.join("nuvio.db")).unwrap());
    let http = HttpClient::new(NetConfig::default()).unwrap();
    let images = ImageCache::new(http.clone(), root.join("images"), 1024).unwrap();
    Arc::new(ApiState::new(database, http, images))
}

fn movies() -> ServerLibrary {
    ServerLibrary {
        id: "10".into(),
        name: "Movies".into(),
        kind: ServerMediaKind::Movie,
        selected: true,
    }
}
fn shows() -> ServerLibrary {
    ServerLibrary {
        id: "20".into(),
        name: "Shows".into(),
        kind: ServerMediaKind::Series,
        selected: true,
    }
}

fn install(
    api: &ApiState,
    provider: Arc<FakeProvider>,
    connection_id: &str,
    libraries: Vec<ServerLibrary>,
) -> ServerConnection {
    register_test_provider(provider);
    let connection = ServerConnection {
        id: connection_id.into(),
        provider_id: "fake".into(),
        name: "Box".into(),
        address: "https://fake.example".into(),
        remote_server_id: "server-1".into(),
        remote_user_id: "user-1".into(),
        user_name: "viewer".into(),
        credential_ref: format!("k{connection_id}"),
        libraries,
        enabled: true,
        use_catalog_metadata: false,
        import_watch_state: false,
    };
    store_connection(api, &connection, "token").unwrap();
    connection
}

fn matcher(
    cached: impl Fn(&str, &str) -> Option<MetaDetails> + Send + Sync + 'static,
    fetch: impl Fn(String, String) -> BoxFuture<'static, Result<Option<MetaDetails>, ServerError>>
    + Send
    + Sync
    + 'static,
    original: impl Fn(i64, ServerMediaKind) -> Option<String> + Send + Sync + 'static,
    now: Arc<AtomicI64>,
) -> ServerMatcher {
    ServerMatcher::new(
        Arc::new(move |_api, kind, id| cached(kind, id)),
        Arc::new(move |_api, kind, id| fetch(kind, id)),
        Arc::new(move |_api, id, kind| original(id, kind)),
        move || now.load(Ordering::SeqCst),
    )
}

fn no_fetch()
-> impl Fn(String, String) -> BoxFuture<'static, Result<Option<MetaDetails>, ServerError>> + Send + Sync + 'static
{
    |_, _| Box::pin(async { Err(ServerError::Failure(ServerFailure::Failed)) })
}

fn no_cached() -> impl Fn(&str, &str) -> Option<MetaDetails> + Send + Sync + 'static {
    |_, _| None
}

fn no_original() -> impl Fn(i64, ServerMediaKind) -> Option<String> + Send + Sync + 'static {
    |_, _| None
}

fn movie_request(parent_id: &str, ids: TrackingExternalIds, name: Option<&str>) -> MatchRequest {
    MatchRequest {
        kind: ServerMediaKind::Movie,
        parent_id: parent_id.into(),
        ids,
        season: None,
        episode: None,
        name: name.map(str::to_string),
        year: None,
    }
}

fn show_meta() -> MetaDetails {
    MetaDetails {
        id: "tt0078788".into(),
        kind: "series".into(),
        name: "Below".into(),
        release_info: Some("2025".into()),
        ..MetaDetails::default()
    }
}

fn ids_fixture() -> TrackingExternalIds {
    TrackingExternalIds {
        imdb: Some("tt0078788".into()),
        tmdb: Some(28),
        ..Default::default()
    }
}

#[tokio::test]
async fn builds_requests_from_catalog_ids() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let matcher = matcher(
        no_cached(),
        no_fetch(),
        no_original(),
        Arc::new(AtomicI64::new(0)),
    );
    let movie = matcher.request(&api, "movie", "tt0111161", None, None).unwrap();
    assert_eq!(movie.kind, ServerMediaKind::Movie);
    assert_eq!(movie.ids.imdb.as_deref(), Some("tt0111161"));
    let episode = matcher
        .request(&api, "series", "tmdb:1399:2:5", None, None)
        .unwrap();
    assert_eq!(episode.ids.tmdb, Some(1399));
    assert_eq!(episode.parent_id, "tmdb:1399");
    assert_eq!(episode.season, Some(2));
    assert_eq!(episode.episode, Some(5));
}

#[tokio::test]
async fn accepts_every_catalog_id_namespace() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let matcher = matcher(
        no_cached(),
        no_fetch(),
        no_original(),
        Arc::new(AtomicI64::new(0)),
    );
    assert_eq!(
        matcher
            .request(&api, "movie", "kitsu:123", None, None)
            .unwrap()
            .ids
            .kitsu,
        Some(123)
    );
    assert!(
        matcher
            .request(&api, "series", "kitsu:123:5", None, None)
            .is_none()
    );
    let episode = matcher
        .request(&api, "series", "kitsu:123:5", Some(1), Some(5))
        .unwrap();
    assert_eq!((episode.season, episode.episode), (Some(1), Some(5)));
    let entries = vec![ServerIndexEntry {
        item_id: "a".into(),
        ids: TrackingExternalIds {
            kitsu: Some(123),
            anilist: Some(9),
            ..Default::default()
        },
        year: None,
    }];
    let index = LibraryIndex::new(&entries);
    assert_eq!(
        index.lookup(&TrackingExternalIds {
            kitsu: Some(123),
            ..Default::default()
        }),
        vec!["a"]
    );
    assert!(
        index
            .lookup(&TrackingExternalIds {
                kitsu: Some(123),
                anilist: Some(8),
                ..Default::default()
            })
            .is_empty()
    );
}

#[tokio::test]
async fn skips_requests_without_exact_ids() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let matcher = matcher(
        no_cached(),
        no_fetch(),
        no_original(),
        Arc::new(AtomicI64::new(0)),
    );
    assert!(
        matcher
            .request(&api, "movie", "someaddon:123", None, None)
            .is_none()
    );
    let server_id = ServerItemRef {
        connection_id: "c1".into(),
        item_id: "x".into(),
    }
    .encode();
    assert!(matcher.request(&api, "movie", &server_id, None, None).is_none());
    assert!(
        matcher
            .request(&api, "channel", "tt0111161", None, None)
            .is_none()
    );
}

#[test]
fn rejects_conflicting_identifiers_but_keeps_duplicate_versions() {
    let entries = vec![
        ServerIndexEntry {
            item_id: "a".into(),
            ids: TrackingExternalIds {
                imdb: Some("tt1".into()),
                tmdb: Some(10),
                ..Default::default()
            },
            year: None,
        },
        ServerIndexEntry {
            item_id: "b".into(),
            ids: TrackingExternalIds {
                imdb: Some("tt1".into()),
                tmdb: Some(99),
                ..Default::default()
            },
            year: None,
        },
        ServerIndexEntry {
            item_id: "c".into(),
            ids: TrackingExternalIds {
                tmdb: Some(10),
                ..Default::default()
            },
            year: None,
        },
        ServerIndexEntry {
            item_id: "d".into(),
            ids: TrackingExternalIds {
                imdb: Some("tt2".into()),
                ..Default::default()
            },
            year: None,
        },
    ];
    let mut index = LibraryIndex::new(&entries).lookup(&TrackingExternalIds {
        imdb: Some("tt1".into()),
        tmdb: Some(10),
        ..Default::default()
    });
    index.sort();
    assert_eq!(index, vec!["a", "c"]);
    assert!(
        LibraryIndex::new(&entries)
            .lookup(&TrackingExternalIds {
                imdb: Some("tt404".into()),
                ..Default::default()
            })
            .is_empty()
    );
}

#[tokio::test]
async fn matches_movies_by_exact_id() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider.indexed_ids.lock().unwrap().insert(
        "42".into(),
        TrackingExternalIds {
            imdb: Some("tt0111161".into()),
            ..Default::default()
        },
    );
    provider.indexed_ids.lock().unwrap().insert(
        "43".into(),
        TrackingExternalIds {
            imdb: Some("tt0068646".into()),
            ..Default::default()
        },
    );
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let matcher = matcher(
        no_cached(),
        no_fetch(),
        no_original(),
        Arc::new(AtomicI64::new(0)),
    );
    let request = matcher.request(&api, "movie", "tt0111161", None, None).unwrap();
    assert!(matcher.supports(&api, &connection, ServerMediaKind::Movie));
    assert_eq!(
        matcher
            .match_title(&api, &connection, request, false)
            .await
            .unwrap(),
        vec![ServerItemRef {
            connection_id: connection.id.clone(),
            item_id: "42".into(),
        }]
    );
}

#[tokio::test]
async fn matches_episodes_through_the_matched_series() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider.indexed_ids.lock().unwrap().insert(
        "500".into(),
        TrackingExternalIds {
            imdb: Some("tt0944947".into()),
            ..Default::default()
        },
    );
    provider.episodes.lock().unwrap().insert(
        (1, 1),
        ServerEpisode {
            item_id: "901".into(),
            premiere_date: Some("2011-04-17".into()),
        },
    );
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let matcher = matcher(
        no_cached(),
        no_fetch(),
        no_original(),
        Arc::new(AtomicI64::new(0)),
    );
    let hit = matcher
        .request(&api, "series", "tt0944947:1:1", Some(1), Some(1))
        .unwrap();
    assert_eq!(
        matcher.match_title(&api, &connection, hit, false).await.unwrap(),
        vec![ServerItemRef {
            connection_id: connection.id.clone(),
            item_id: "901".into(),
        }]
    );
    let miss = matcher
        .request(&api, "series", "tt0944947:1:2", Some(1), Some(2))
        .unwrap();
    assert!(
        matcher
            .match_title(&api, &connection, miss, false)
            .await
            .unwrap()
            .is_empty()
    );
}

fn name_provider(ids: TrackingExternalIds) -> Arc<FakeProvider> {
    let provider = Arc::new(FakeProvider::default());
    provider
        .indexed_ids
        .lock()
        .unwrap()
        .insert("500".into(), ids.clone());
    provider.episodes.lock().unwrap().insert(
        (1, 3),
        ServerEpisode {
            item_id: "ep3".into(),
            premiere_date: None,
        },
    );
    provider.episodes.lock().unwrap().insert(
        (1, 4),
        ServerEpisode {
            item_id: "ep4".into(),
            premiere_date: None,
        },
    );
    let lookup: TitleLookupFn = Arc::new(move |_, query| {
        let result = query.name.as_ref().map(|_| {
            vec![ServerIndexEntry {
                item_id: "500".into(),
                ids: ids.clone(),
                year: Some(2025),
            }]
        });
        Box::pin(async move { Ok(result) })
    });
    Arc::new(FakeProvider::with_title_lookup(
        (*provider).clone_for_lookup(),
        lookup,
    ))
}

// Helper retained as a small copy for test closures that need a fresh provider closure.
impl FakeProvider {
    fn clone_for_lookup(&self) -> Self {
        Self {
            indexed_ids: Mutex::new(self.indexed_ids.lock().unwrap().clone()),
            index_requests: AtomicUsize::new(0),
            title_lookup: None,
            title_queries: Mutex::new(Vec::new()),
            episodes: Mutex::new(self.episodes.lock().unwrap().clone()),
            transcodes: AtomicBool::new(false),
            played_changes: Mutex::new(Vec::new()),
            failing_played: Mutex::new(std::collections::HashSet::new()),
            user_states: Mutex::new(HashMap::new()),
            reported: Mutex::new(Vec::new()),
            details_requests: Mutex::new(Vec::new()),
            search_items: Mutex::new(Vec::new()),
            searches: Mutex::new(Vec::new()),
            failing_libraries: Mutex::new(std::collections::HashSet::new()),
            cancelled_libraries: Mutex::new(std::collections::HashSet::new()),
        }
    }
}

#[tokio::test]
async fn finds_titles_without_indexing_and_caches_hits_and_misses() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let ids = TrackingExternalIds {
        imdb: Some("tt0111161".into()),
        ..Default::default()
    };
    let lookup_ids = ids.clone();
    let provider = Arc::new(
        FakeProvider::default().with_title_lookup(Arc::new(move |_, query| {
            let result = if query.ids == lookup_ids {
                vec![ServerIndexEntry {
                    item_id: "42".into(),
                    ids: lookup_ids.clone(),
                    year: None,
                }]
            } else {
                Vec::new()
            };
            Box::pin(async move { Ok(Some(result)) })
        })),
    );
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let now = Arc::new(AtomicI64::new(0));
    let matcher = matcher(no_cached(), no_fetch(), no_original(), now.clone());
    let missing_ids = TrackingExternalIds {
        imdb: Some("tt404".into()),
        tmdb: Some(404),
        ..Default::default()
    };
    for _ in 0..2 {
        assert_eq!(
            matcher
                .match_title(
                    &api,
                    &connection,
                    movie_request("tt0111161", ids.clone(), None),
                    false
                )
                .await
                .unwrap(),
            vec![ServerItemRef {
                connection_id: connection.id.clone(),
                item_id: "42".into(),
            }]
        );
        assert!(
            matcher
                .match_title(
                    &api,
                    &connection,
                    movie_request("tt404", missing_ids.clone(), None),
                    false
                )
                .await
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(provider.title_queries().len(), 2);
    assert_eq!(provider.index_requests(), 0);
    matcher
        .match_title(
            &api,
            &connection,
            movie_request("tt0111161", ids.clone(), None),
            true,
        )
        .await
        .unwrap();
    assert_eq!(provider.title_queries().len(), 3);
    now.fetch_add(600_001, Ordering::SeqCst);
    matcher
        .match_title(&api, &connection, movie_request("tt0111161", ids, None), false)
        .await
        .unwrap();
    assert_eq!(provider.title_queries().len(), 4);
}

#[tokio::test]
async fn remembers_the_show_after_cached_details_disappear() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let ids = ids_fixture();
    let provider = name_provider(ids.clone());
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let cached = Arc::new(Mutex::new(Some(show_meta())));
    let cached_hook = cached.clone();
    let now = Arc::new(AtomicI64::new(0));
    let matcher = matcher(
        move |_, _| cached_hook.lock().unwrap().clone(),
        |_, _| Box::pin(async { Err(ServerError::Failure(ServerFailure::Failed)) }),
        no_original(),
        now.clone(),
    );
    let third = matcher
        .request(&api, "series", "tt0078788:1:3", None, None)
        .unwrap();
    assert_eq!(
        matcher
            .match_title(&api, &connection, third, false)
            .await
            .unwrap(),
        vec![ServerItemRef {
            connection_id: connection.id.clone(),
            item_id: "ep3".into(),
        }]
    );
    *cached.lock().unwrap() = None;
    let fourth = matcher
        .request(&api, "series", "tt0078788:1:4", None, None)
        .unwrap();
    assert_eq!(fourth.name.as_deref(), Some("Below"));
    assert_eq!(fourth.year, Some(2025));
    assert_eq!(
        matcher
            .match_title(&api, &connection, fourth.clone(), false)
            .await
            .unwrap(),
        vec![ServerItemRef {
            connection_id: connection.id.clone(),
            item_id: "ep4".into(),
        }]
    );
    assert_eq!(provider.title_queries().len(), 1);
    now.fetch_add(600_001, Ordering::SeqCst);
    matcher
        .match_title(&api, &connection, fourth, false)
        .await
        .unwrap();
    assert_eq!(provider.title_queries().len(), 2);
    assert_eq!(provider.index_requests(), 0);
}

#[tokio::test]
async fn fetches_missing_details_and_reuses_the_name_for_later_episodes() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let ids = ids_fixture();
    let provider = name_provider(ids);
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let fetches = Arc::new(AtomicUsize::new(0));
    let fetches_hook = fetches.clone();
    let now = Arc::new(AtomicI64::new(0));
    let matcher = matcher(
        no_cached(),
        move |kind, id| {
            let fetches = fetches_hook.clone();
            Box::pin(async move {
                assert_eq!(kind, "series");
                assert_eq!(id, "tt0078788");
                fetches.fetch_add(1, Ordering::SeqCst);
                Ok(Some(show_meta()))
            })
        },
        no_original(),
        now,
    );
    let third = matcher
        .request(&api, "series", "tt0078788:1:3", None, None)
        .unwrap();
    assert!(third.name.is_none());
    assert_eq!(
        matcher
            .match_title(&api, &connection, third, false)
            .await
            .unwrap(),
        vec![ServerItemRef {
            connection_id: connection.id.clone(),
            item_id: "ep3".into(),
        }]
    );
    let fourth = matcher
        .request(&api, "series", "tt0078788:1:4", None, None)
        .unwrap();
    assert_eq!(fourth.name.as_deref(), Some("Below"));
    assert_eq!(
        matcher
            .match_title(&api, &connection, fourth, false)
            .await
            .unwrap(),
        vec![ServerItemRef {
            connection_id: connection.id.clone(),
            item_id: "ep4".into(),
        }]
    );
    assert_eq!(fetches.load(Ordering::SeqCst), 1);
    assert_eq!(provider.title_queries().len(), 2);
    assert_eq!(provider.index_requests(), 0);
}

#[tokio::test]
async fn slow_metadata_falls_back_after_three_seconds() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let ids = ids_fixture();
    let provider = name_provider(ids.clone());
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let now = Arc::new(AtomicI64::new(0));
    let matcher = matcher(
        no_cached(),
        |_, _| {
            Box::pin(async {
                tokio::time::sleep(Duration::from_millis(20_000)).await;
                Ok(Some(show_meta()))
            })
        },
        no_original(),
        now,
    );
    let request = MatchRequest {
        kind: ServerMediaKind::Series,
        parent_id: "tt0078788".into(),
        ids,
        season: Some(1),
        episode: Some(4),
        name: None,
        year: None,
    };
    let started = std::time::Instant::now();
    assert_eq!(
        matcher
            .match_title(&api, &connection, request, false)
            .await
            .unwrap(),
        vec![ServerItemRef {
            connection_id: connection.id.clone(),
            item_id: "ep4".into(),
        }]
    );
    assert!(started.elapsed() >= Duration::from_millis(2_800));
    assert_eq!(provider.index_requests(), 1);
}

#[tokio::test]
async fn missing_or_failed_metadata_uses_the_index() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let ids = ids_fixture();
    let provider = name_provider(ids.clone());
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let request = MatchRequest {
        kind: ServerMediaKind::Series,
        parent_id: "tt0078788".into(),
        ids,
        season: Some(1),
        episode: Some(4),
        name: None,
        year: None,
    };
    let now = Arc::new(AtomicI64::new(0));
    let fetches: Vec<TestFetch> = vec![
        Box::new(|_, _| Box::pin(async { Ok(None) })),
        Box::new(|_, _| Box::pin(async { Err(ServerError::Failure(ServerFailure::Failed)) })),
        Box::new(|_, _| {
            let mut meta = show_meta();
            meta.name = " ".into();
            Box::pin(async move { Ok(Some(meta)) })
        }),
    ];
    for fetch in fetches {
        let matcher = matcher(no_cached(), fetch, no_original(), now.clone());
        assert_eq!(
            matcher
                .match_title(&api, &connection, request.clone(), false)
                .await
                .unwrap(),
            vec![ServerItemRef {
                connection_id: connection.id.clone(),
                item_id: "ep4".into(),
            }]
        );
    }
    assert_eq!(provider.index_requests(), 3);
}

/// LOG-09: a library's name is its owner's; the log tells it by its place in the server's list.
#[tokio::test]
async fn the_log_names_a_library_by_its_number() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let lines = crate::logging::captured_lines();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let ids = ids_fixture();
    let provider = name_provider(ids.clone());
    let named = |library: ServerLibrary, name: &str| ServerLibrary {
        name: name.into(),
        ..library
    };
    let connection = install(
        &api,
        provider.clone(),
        "cfake",
        vec![
            ServerLibrary {
                selected: false,
                ..named(shows(), "Attic Tapes One")
            },
            named(movies(), "Attic Tapes Two"),
        ],
    );
    let matcher = matcher(
        no_cached(),
        no_fetch(),
        no_original(),
        Arc::new(AtomicI64::new(0)),
    );
    matcher
        .match_title(&api, &connection, movie_request("tt0078788", ids, None), false)
        .await
        .unwrap();
    let lines = lines();
    assert!(
        lines
            .iter()
            .any(|line| line.contains("items in fake library #2 in ")),
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|line| line.contains("Attic Tapes")),
        "{lines:?}"
    );
}

#[tokio::test]
async fn cancellation_does_not_start_an_index() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let ids = ids_fixture();
    let provider = name_provider(ids.clone());
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let now = Arc::new(AtomicI64::new(0));
    let matcher = matcher(
        no_cached(),
        |_, _| Box::pin(async { Err(ServerError::Cancelled) }),
        no_original(),
        now,
    );
    let error = matcher
        .match_title(&api, &connection, movie_request("tt0078788", ids, None), false)
        .await
        .unwrap_err();
    assert!(matches!(error, ServerError::Cancelled));
    assert_eq!(provider.index_requests(), 0);
}

#[tokio::test]
async fn slow_lookup_times_out_without_blocking_another_connection() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let ids = ids_fixture();
    let lookup_ids = ids.clone();
    let provider = Arc::new(
        FakeProvider::default().with_title_lookup(Arc::new(move |library, _| {
            let entries = vec![ServerIndexEntry {
                item_id: "42".into(),
                ids: lookup_ids.clone(),
                year: None,
            }];
            let slow = library.id == "slow";
            Box::pin(async move {
                if slow {
                    tokio::time::sleep(Duration::from_millis(20_000)).await;
                }
                Ok(Some(entries))
            })
        })),
    );
    let slow = install(
        &api,
        provider.clone(),
        "cfake",
        vec![ServerLibrary {
            id: "slow".into(),
            ..movies()
        }],
    );
    let quick = install(&api, provider.clone(), "cother", vec![movies(), shows()]);
    let matcher = Arc::new(matcher(
        no_cached(),
        no_fetch(),
        no_original(),
        Arc::new(AtomicI64::new(0)),
    ));
    let slow_task = {
        let api = api.clone();
        let matcher = matcher.clone();
        let slow = slow.clone();
        let ids = ids.clone();
        tokio::spawn(async move {
            let request = movie_request("tt0078788", ids, None);
            matcher.match_title(&api, &slow, request, false).await
        })
    };
    let started = std::time::Instant::now();
    let quick_result = matcher
        .match_title(&api, &quick, movie_request("tt0078788", ids, None), false)
        .await
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(
        quick_result,
        vec![ServerItemRef {
            connection_id: quick.id.clone(),
            item_id: "42".into(),
        }]
    );
    let slow_result = slow_task.await.unwrap();
    assert_eq!(slow_result.unwrap_err().failure(), ServerFailure::Incomplete);
    assert_eq!(provider.index_requests(), 0);
}

#[tokio::test]
async fn concurrent_requests_share_one_lookup() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let ids = ids_fixture();
    let lookup_ids = ids.clone();
    let provider = Arc::new(FakeProvider::default().with_title_lookup(Arc::new(move |_, _| {
        let entries = vec![ServerIndexEntry {
            item_id: "42".into(),
            ids: lookup_ids.clone(),
            year: None,
        }];
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            Ok(Some(entries))
        })
    })));
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let matcher = matcher(
        no_cached(),
        no_fetch(),
        no_original(),
        Arc::new(AtomicI64::new(0)),
    );
    let first = matcher.match_title(
        &api,
        &connection,
        movie_request("tt0078788", ids.clone(), None),
        false,
    );
    let second = matcher.match_title(&api, &connection, movie_request("tt0078788", ids, None), false);
    let (first, second) = tokio::join!(first, second);
    assert_eq!(first.unwrap(), second.unwrap());
    assert_eq!(provider.title_queries().len(), 1);
}

#[tokio::test]
async fn verifies_search_results_before_matching() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let ids = ids_fixture();
    let provider = Arc::new(FakeProvider::default().with_title_lookup(Arc::new(|_, _| {
        Box::pin(async {
            Ok(Some(vec![ServerIndexEntry {
                item_id: "wrong".into(),
                ids: TrackingExternalIds {
                    imdb: Some("tt999".into()),
                    ..Default::default()
                },
                year: None,
            }]))
        })
    })));
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let matcher = matcher(
        no_cached(),
        no_fetch(),
        no_original(),
        Arc::new(AtomicI64::new(0)),
    );
    let request = movie_request("tt0078788", ids, Some("Apocalypse Now"));
    assert!(
        matcher
            .match_title(&api, &connection, request, false)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(provider.index_requests(), 0);
}

#[tokio::test]
async fn passes_the_cached_original_title_to_the_provider() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let ids = ids_fixture();
    let provider = Arc::new(
        FakeProvider::default().with_title_lookup(Arc::new(|_, _| Box::pin(async { Ok(Some(Vec::new())) }))),
    );
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let matcher = matcher(
        no_cached(),
        no_fetch(),
        |id, kind| {
            assert_eq!(id, 28);
            assert_eq!(kind, ServerMediaKind::Movie);
            Some("Original".into())
        },
        Arc::new(AtomicI64::new(0)),
    );
    matcher
        .match_title(
            &api,
            &connection,
            movie_request("tt0078788", ids, Some("Localized")),
            false,
        )
        .await
        .unwrap();
    assert_eq!(
        provider.title_queries().single().original_name.as_deref(),
        Some("Original")
    );
    assert_eq!(provider.index_requests(), 0);
}

#[tokio::test]
async fn clear_discards_remembered_names_and_lookups() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let ids = ids_fixture();
    let provider = name_provider(ids);
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let cached = Arc::new(Mutex::new(Some(show_meta())));
    let cached_hook = cached.clone();
    let matcher = matcher(
        move |_, _| cached_hook.lock().unwrap().clone(),
        no_fetch(),
        no_original(),
        Arc::new(AtomicI64::new(0)),
    );
    let request = matcher
        .request(&api, "series", "tt0078788:1:4", None, None)
        .unwrap();
    matcher
        .match_title(&api, &connection, request.clone(), false)
        .await
        .unwrap();
    *cached.lock().unwrap() = None;
    matcher.clear();
    assert!(
        matcher
            .request(&api, "series", "tt0078788:1:4", None, None)
            .unwrap()
            .name
            .is_none()
    );
    matcher
        .match_title(&api, &connection, request, false)
        .await
        .unwrap();
    assert_eq!(provider.title_queries().len(), 2);
}

#[tokio::test]
async fn library_changes_invalidate_lookups_without_building_an_index() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let ids = ids_fixture();
    let provider = Arc::new(
        FakeProvider::default().with_title_lookup(Arc::new(|_, _| Box::pin(async { Ok(Some(Vec::new())) }))),
    );
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let matcher = matcher(
        no_cached(),
        no_fetch(),
        no_original(),
        Arc::new(AtomicI64::new(0)),
    );
    assert!(matcher.supports(&api, &connection, ServerMediaKind::Movie));
    assert_eq!(provider.title_queries().len(), 0);
    matcher
        .match_title(
            &api,
            &connection,
            movie_request("tt0078788", ids.clone(), None),
            false,
        )
        .await
        .unwrap();
    set_library_selected(&api, &connection.id, "10", false).unwrap();
    set_library_selected(&api, &connection.id, "10", true).unwrap();
    let fresh = load_connection(&api, &connection.id).unwrap();
    matcher
        .match_title(&api, &fresh, movie_request("tt0078788", ids, None), false)
        .await
        .unwrap();
    assert_eq!(provider.title_queries().len(), 2);
    assert_eq!(provider.index_requests(), 0);
}

#[test]
fn rejects_episodes_with_different_air_dates() {
    use nuvio_engines::servers::matcher::dates_compatible;
    assert!(dates_compatible(
        Some("2011-04-17"),
        Some("2011-04-18T01:00:00.0000000Z")
    ));
    assert!(dates_compatible(None, Some("2011-04-18")));
    assert!(!dates_compatible(Some("2011-04-17"), Some("2011-05-01")));
}

#[tokio::test]
async fn keeps_the_parsed_season_when_the_episode_is_given() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let matcher = matcher(
        no_cached(),
        no_fetch(),
        no_original(),
        Arc::new(AtomicI64::new(0)),
    );
    let request = matcher
        .request(&api, "series", "tvdb:1:2:x", None, Some(5))
        .unwrap();
    assert_eq!((request.season, request.episode), (Some(2), Some(5)));
}

#[tokio::test]
async fn converts_tmdb_only_ids_to_imdb_and_caches_it() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider.indexed_ids.lock().unwrap().insert(
        "42".into(),
        TrackingExternalIds {
            imdb: Some("tt0133093".into()),
            ..Default::default()
        },
    );
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let conversions = Arc::new(AtomicUsize::new(0));
    let conversions_hook = conversions.clone();
    let matcher = matcher(
        no_cached(),
        no_fetch(),
        no_original(),
        Arc::new(AtomicI64::new(0)),
    )
    .with_conversion_hooks(
        Arc::new(move |_api, tmdb_id, kind| {
            let conversions = conversions_hook.clone();
            Box::pin(async move {
                assert_eq!(tmdb_id, 603);
                assert_eq!(kind, ServerMediaKind::Movie);
                conversions.fetch_add(1, Ordering::SeqCst);
                Some("tt0133093".to_string())
            })
        }),
        Arc::new(|_api, _imdb, _kind| Box::pin(async { None })),
    );
    let request = MatchRequest {
        kind: ServerMediaKind::Movie,
        parent_id: "tmdb:603".into(),
        ids: TrackingExternalIds {
            tmdb: Some(603),
            ..Default::default()
        },
        season: None,
        episode: None,
        name: None,
        year: None,
    };
    for _ in 0..2 {
        assert_eq!(
            matcher
                .match_title(&api, &connection, request.clone(), false)
                .await
                .unwrap(),
            vec![ServerItemRef {
                connection_id: connection.id.clone(),
                item_id: "42".into(),
            }]
        );
    }
    assert_eq!(conversions.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn converts_imdb_only_ids_to_tmdb_for_original_title() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(
        FakeProvider::default().with_title_lookup(Arc::new(|_, _| Box::pin(async { Ok(Some(Vec::new())) }))),
    );
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let conversions = Arc::new(AtomicUsize::new(0));
    let conversions_hook = conversions.clone();
    let matcher = matcher(
        no_cached(),
        no_fetch(),
        |tmdb_id, kind| {
            assert_eq!(tmdb_id, 603);
            assert_eq!(kind, ServerMediaKind::Movie);
            Some("Original".into())
        },
        Arc::new(AtomicI64::new(0)),
    )
    .with_conversion_hooks(
        Arc::new(|_api, _tmdb, _kind| Box::pin(async { panic!("imdb is already present") })),
        Arc::new(move |_api, imdb, kind| {
            let conversions = conversions_hook.clone();
            Box::pin(async move {
                assert_eq!(imdb, "tt0133093");
                assert_eq!(kind, ServerMediaKind::Movie);
                conversions.fetch_add(1, Ordering::SeqCst);
                Some("603".to_string())
            })
        }),
    );
    matcher
        .match_title(
            &api,
            &connection,
            movie_request(
                "tt0133093",
                TrackingExternalIds {
                    imdb: Some("tt0133093".into()),
                    ..Default::default()
                },
                Some("The Matrix"),
            ),
            false,
        )
        .await
        .unwrap();
    let query = provider.title_queries().single();
    assert_eq!(query.ids.tmdb, Some(603));
    assert_eq!(query.original_name.as_deref(), Some("Original"));
    assert_eq!(conversions.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn rejects_extra_position_segments() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let matcher = matcher(
        no_cached(),
        no_fetch(),
        no_original(),
        Arc::new(AtomicI64::new(0)),
    );
    assert!(
        matcher
            .request(&api, "series", "tvdb:1:2:3:4", None, None)
            .is_none()
    );
}

#[tokio::test]
async fn clear_cancels_waiting_lookups_immediately() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default().with_title_lookup(Arc::new(|_, _| {
        Box::pin(async {
            tokio::time::sleep(Duration::from_millis(20_000)).await;
            Ok(Some(Vec::new()))
        })
    })));
    let connection = install(&api, provider, "cfake", vec![movies(), shows()]);
    let matcher = Arc::new(matcher(
        no_cached(),
        no_fetch(),
        no_original(),
        Arc::new(AtomicI64::new(0)),
    ));
    let ids_a = ids_fixture();
    let ids_b = TrackingExternalIds {
        imdb: Some("tt0133093".into()),
        tmdb: Some(603),
        ..Default::default()
    };
    let spawn_waiting = |parent: &str, ids: TrackingExternalIds| {
        let api = api.clone();
        let matcher = matcher.clone();
        let connection = connection.clone();
        let parent = parent.to_string();
        tokio::spawn(async move {
            matcher
                .match_title(&api, &connection, movie_request(&parent, ids, None), false)
                .await
        })
    };
    let first = spawn_waiting("tt0078788", ids_a);
    let second = spawn_waiting("tt0133093", ids_b);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let started = std::time::Instant::now();
    matcher.clear();
    let first = tokio::time::timeout(Duration::from_secs(1), first)
        .await
        .expect("first waiter must wake up")
        .unwrap();
    let second = tokio::time::timeout(Duration::from_secs(1), second)
        .await
        .expect("second waiter must wake up")
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(matches!(first, Err(ServerError::Cancelled)));
    assert!(matches!(second, Err(ServerError::Cancelled)));
}

#[tokio::test]
async fn shared_lookup_adds_server_groups_for_catalog_items() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    ServerMatcher::shared().clear();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider.indexed_ids.lock().unwrap().insert(
        "42".into(),
        TrackingExternalIds {
            imdb: Some("tt0111161".into()),
            ..Default::default()
        },
    );
    let connection = install(&api, provider, "cfake", vec![movies(), shows()]);
    let sources = crate::servers_streams::server_sources(&api, "movie", "tt0111161", None, None);
    let source = sources.single();
    assert_eq!(source.addon_id, format!("server:{}", connection.id));
    let streams = crate::servers_streams::streams_for_addon(
        &api,
        "movie",
        "tt0111161",
        &source.addon_id,
        None,
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(streams[0].server_target.as_ref().unwrap().item.item_id, "42");
    let empty = crate::servers_streams::streams_for_addon(
        &api,
        "movie",
        "tt0068646",
        &source.addon_id,
        None,
        None,
        false,
    )
    .await
    .unwrap();
    assert!(empty.is_empty());
}

#[tokio::test]
async fn home_rows_and_paged_library_and_details() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    let connection = install(&api, provider, "cfake", vec![movies(), shows()]);
    let rows = crate::servers_catalog::home_definitions(&api);
    let keys: Vec<String> = rows.iter().map(|row| row.key.clone()).collect();
    assert_eq!(keys[0], format!("server:{}:resume", connection.id));
    assert!(rows[0].default_title.ends_with("Continue watching"));
    assert!(keys.contains(&format!("server:{}:10", connection.id)));
    let first_page = crate::servers_catalog::catalog_page(&api, &connection.id, "10", 0, 50)
        .await
        .unwrap();
    assert_eq!(first_page.raw_item_count, 50);
    assert_eq!(first_page.next_skip, Some(50));
    assert_eq!(first_page.has_more, Some(true));
    let page = crate::servers_catalog::catalog_page(&api, &connection.id, "10", 100, 50)
        .await
        .unwrap();
    assert_eq!(page.raw_item_count, 20);
    assert_eq!(page.next_skip, None);
    assert_eq!(page.has_more, Some(false));
    assert_eq!(
        page.items[0].id,
        ServerItemRef {
            connection_id: connection.id.clone(),
            item_id: "100".into()
        }
        .encode()
    );
    let details = crate::servers_catalog::meta_details(
        &api,
        &ServerItemRef {
            connection_id: connection.id.clone(),
            item_id: "500".into(),
        }
        .encode(),
    )
    .await
    .unwrap();
    assert_eq!(details.kind, "series");
    assert_eq!(details.videos.len(), 1);
    set_library_selected(&api, &connection.id, "10", false).unwrap();
    assert!(
        crate::servers_catalog::home_definitions(&api)
            .iter()
            .all(|row| row.key != format!("server:{}:10", connection.id))
    );
}

#[tokio::test]
async fn server_stream_candidates_prepare_playback() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    let connection = install(&api, provider, "cfake", vec![movies(), shows()]);
    let reference = ServerItemRef {
        connection_id: connection.id.clone(),
        item_id: "42".into(),
    };
    let sources = crate::servers_streams::server_sources(&api, "movie", &reference.encode(), None, None);
    assert_eq!(sources.single().addon_id, format!("server:{}", connection.id));
    let streams = crate::servers_streams::streams_for_addon(
        &api,
        "movie",
        &reference.encode(),
        &format!("server:{}", connection.id),
        None,
        None,
        false,
    )
    .await
    .unwrap();
    let stream = streams.single();
    assert_eq!(stream.behavior_hints.filename.as_deref(), Some("item-42.mkv"));
    assert_eq!(
        stream.server_target.as_ref().unwrap().media_source_id.as_deref(),
        Some("src-42")
    );
    let prepared = crate::servers_streams::prepare_stream(&api, stream)
        .await
        .unwrap();
    assert_eq!(prepared.url.as_deref(), Some("https://fake.example/42"));
    assert_eq!(
        prepared
            .behavior_hints
            .proxy_headers
            .as_ref()
            .and_then(|headers| headers.request.as_ref())
            .and_then(|headers| headers.get("X-Test"))
            .map(String::as_str),
        Some("1")
    );
    assert_eq!(prepared.external_subtitles.len(), 1);
}

#[tokio::test]
async fn playback_availability_server_can_serve_rules() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    let connection = install(&api, provider, "cfake", vec![movies(), shows()]);
    let native = ServerItemRef {
        connection_id: connection.id.clone(),
        item_id: "42".into(),
    }
    .encode();
    assert!(crate::api::server_can_serve(&api, "movie", &native));
    assert!(crate::api::server_can_serve(&api, "movie", "tt0111161"));
    assert!(!crate::api::server_can_serve(&api, "channel", "tt0111161"));
    assert!(!crate::api::server_can_serve(
        &api,
        "movie",
        &ServerItemRef {
            connection_id: "cmissing".into(),
            item_id: "42".into()
        }
        .encode()
    ));
    assert!(set_enabled(&api, &connection.id, false));
    assert!(!crate::api::server_can_serve(&api, "movie", &native));
    assert!(!crate::api::server_can_serve(&api, "movie", "tt0111161"));
}

#[tokio::test]
async fn item_ref_sources_and_missing_connection_errors() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    let connection = install(&api, provider, "cfake", vec![movies(), shows()]);
    assert!(set_enabled(&api, &connection.id, false));
    let reference = ServerItemRef {
        connection_id: connection.id.clone(),
        item_id: "42".into(),
    };
    let sources = crate::servers_streams::server_sources(&api, "movie", &reference.encode(), None, None);
    assert_eq!(sources.single().addon_id, format!("server:{}", connection.id));
    let error = crate::servers_streams::streams_for_addon(
        &api,
        "movie",
        &reference.encode(),
        &format!("server:{}", connection.id),
        None,
        None,
        false,
    )
    .await
    .unwrap_err();
    assert_eq!(error.failure(), ServerFailure::Unreachable);
    let missing = crate::servers_streams::streams_for_addon(
        &api,
        "movie",
        &reference.encode(),
        "server:cmissing",
        None,
        None,
        false,
    )
    .await
    .unwrap_err();
    assert_eq!(missing.failure(), ServerFailure::NotFound);
    assert_eq!(
        crate::servers::failure_code(ServerFailure::AuthRequired),
        "AUTH_REQUIRED"
    );
    assert_eq!(
        crate::servers::failure_code(ServerFailure::RemotePlaybackBlocked),
        "REMOTE_PLAYBACK_BLOCKED"
    );
}

#[tokio::test]
async fn production_matcher_reads_cached_meta_for_title_and_year() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let meta = MetaDetails {
        id: "tt0111161".into(),
        kind: "movie".into(),
        name: "The Shawshank Redemption".into(),
        release_info: Some("1994-09-23".into()),
        ..MetaDetails::default()
    };
    api.cache_meta("movie", "tt0111161", &meta);
    let request = crate::servers_matcher::ServerMatcher::production()
        .request(&api, "movie", "tt0111161", None, None)
        .unwrap();
    assert_eq!(request.name.as_deref(), Some("The Shawshank Redemption"));
    assert_eq!(request.year, Some(1994));
}

#[tokio::test]
async fn library_shelves_cover_selected_libraries_and_fail_independently() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider
        .failing_libraries
        .lock()
        .unwrap()
        .insert("20".to_string());
    let connection = install(&api, provider, "cfake", vec![movies(), shows()]);
    let shelves = crate::servers_catalog::library_shelves(&api, 18).await.unwrap();
    assert_eq!(shelves.len(), 2);
    assert_eq!(
        shelves[0].reference.title,
        format!("{} \u{00b7} Movies", connection.name)
    );
    let section = shelves[0].section.as_ref().unwrap();
    assert_eq!(section.items.len(), 18);
    assert!(section.has_more);
    assert_eq!(section.manifest_url, format!("server:{}", connection.id));
    assert!(shelves[1].section.is_none());
    assert_eq!(shelves[1].failure.as_deref(), Some("UNREACHABLE"));
    assert!(set_enabled(&api, &connection.id, false));
    assert!(
        crate::servers_catalog::library_shelves(&api, 18)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn title_libraries_for_discover_exclude_collections_and_propagate_cancel() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    let collection = ServerLibrary {
        id: "30".into(),
        name: "Featured".into(),
        kind: ServerMediaKind::Collection,
        selected: true,
    };
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), collection]);
    let libraries = crate::servers_catalog::title_libraries(&api);
    assert_eq!(
        libraries
            .iter()
            .map(|reference| reference.library.id.as_str())
            .collect::<Vec<_>>(),
        vec!["10"]
    );
    provider
        .cancelled_libraries
        .lock()
        .unwrap()
        .insert("10".to_string());
    assert!(matches!(
        crate::servers_catalog::library_shelves(&api, 18).await,
        Err(ServerError::Cancelled)
    ));
    let _ = connection;
}

#[tokio::test]
async fn collection_cards_open_their_contents_as_a_catalog() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    let connection = install(&api, provider, "cfake", vec![movies(), shows()]);
    let encoded = ServerItemRef {
        connection_id: connection.id.clone(),
        item_id: "c-popular".into(),
    }
    .encode();
    let target = crate::servers_catalog::collection_target(&api, &encoded, "collection").unwrap();
    assert_eq!(target.connection_id, connection.id);
    assert_eq!(target.collection_id, "collection:c-popular");
    assert!(crate::servers_catalog::collection_target(&api, &encoded, "movie").is_none());
    let page = crate::servers_catalog::catalog_page(&api, &connection.id, &target.collection_id, 0, 50)
        .await
        .unwrap();
    let kinds: Vec<&str> = page.items.iter().map(|item| item.kind.as_str()).collect();
    assert_eq!(kinds, vec!["movie", "series"]);
    assert_eq!(page.next_skip, None);
}

fn server_stream(connection_id: &str, item_id: &str) -> StreamItem {
    StreamItem {
        name: Some("Original".into()),
        addon_id: format!("server:{connection_id}"),
        server_target: Some(StreamServerTarget {
            item: StreamServerItemRef {
                connection_id: connection_id.into(),
                item_id: item_id.into(),
            },
            media_source_id: Some(format!("src-{item_id}")),
        }),
        ..StreamItem::default()
    }
}

#[tokio::test]
async fn reports_a_server_play_in_order_and_stops_once() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider.transcodes.store(true, Ordering::SeqCst);
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let prepared = crate::servers_playback::prepare(&api, server_stream(&connection.id, "42"))
        .await
        .unwrap();
    let url = prepared.url.clone().unwrap();
    crate::servers_playback::on_playback_snapshot(Some(&url), 0, true, false, false);
    tokio::time::sleep(Duration::from_millis(30)).await;
    crate::servers_playback::on_playback_snapshot(Some(&url), 30_000, false, false, false);
    tokio::time::sleep(Duration::from_millis(30)).await;
    crate::servers_playback::on_playback_snapshot(Some(&url), 30_000, true, false, false);
    tokio::time::sleep(Duration::from_millis(30)).await;
    crate::servers_playback::on_playback_snapshot(Some(&url), 50_000, true, false, true);
    tokio::time::sleep(Duration::from_millis(50)).await;
    crate::servers_playback::stop(Some(&url));
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(
        *provider.reported.lock().unwrap(),
        vec![
            ServerPlaybackEventType::Start,
            ServerPlaybackEventType::Pause,
            ServerPlaybackEventType::Resume,
            ServerPlaybackEventType::Stop,
        ]
    );
}

#[tokio::test]
async fn stop_is_last_even_with_queued_progress() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider.transcodes.store(true, Ordering::SeqCst);
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let prepared = crate::servers_playback::prepare(&api, server_stream(&connection.id, "42"))
        .await
        .unwrap();
    let url = prepared.url.clone().unwrap();
    crate::servers_playback::on_playback_snapshot(Some(&url), 0, true, false, false);
    for index in 1..=20 {
        crate::servers_playback::on_playback_snapshot(Some(&url), index * 10_000, true, false, false);
    }
    crate::servers_playback::stop(Some(&url));
    tokio::time::sleep(Duration::from_millis(80)).await;
    let reported = provider.reported.lock().unwrap().clone();
    assert_eq!(reported.first(), Some(&ServerPlaybackEventType::Start));
    assert_eq!(reported.last(), Some(&ServerPlaybackEventType::Stop));
    assert_eq!(
        reported
            .iter()
            .filter(|event| **event == ServerPlaybackEventType::Stop)
            .count(),
        1
    );
}

#[tokio::test]
async fn direct_play_leaves_tracks_to_the_player() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let prepared = crate::servers_playback::prepare(&api, server_stream(&connection.id, "42"))
        .await
        .unwrap();
    let url = prepared.url.clone().unwrap();
    assert_eq!(
        crate::servers_playback::playback_session(Some(&url))
            .unwrap()
            .play_method,
        ServerPlayMethod::DirectPlay
    );
    assert!(crate::servers_playback::audio_tracks(Some(&url)).is_empty());
    assert!(crate::servers_playback::burn_in_subtitles(Some(&url)).is_empty());
    assert!(
        crate::servers_playback::switch_audio(&api, &url, 2)
            .await
            .is_none()
    );
    assert!(
        crate::servers_playback::switch_subtitle(&api, &url, Some(3))
            .await
            .is_none()
    );
    assert!(crate::servers_playback::is_server_source(Some(&url)));
    assert!(crate::servers_playback::fallback(&api, &url).await.is_none());
    crate::servers_playback::stop(Some(&url));
}

#[tokio::test]
async fn transcode_audio_and_subtitle_switches_restart() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider.transcodes.store(true, Ordering::SeqCst);
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let prepared = crate::servers_playback::prepare(&api, server_stream(&connection.id, "42"))
        .await
        .unwrap();
    let url = prepared.url.clone().unwrap();
    assert_eq!(
        crate::servers_playback::playback_session(Some(&url))
            .unwrap()
            .play_method,
        ServerPlayMethod::Transcode
    );
    assert_eq!(crate::servers_playback::audio_tracks(Some(&url)).len(), 2);
    assert_eq!(crate::servers_playback::burn_in_subtitles(Some(&url)).len(), 1);
    let japanese = crate::servers_playback::switch_audio(&api, &url, 2)
        .await
        .unwrap();
    assert!(japanese.url.contains("AudioStreamIndex=2"));
    assert!(!crate::servers_playback::is_server_source(Some(&url)));
    assert!(crate::servers_playback::is_server_source(Some(&japanese.url)));
    let burned_in = crate::servers_playback::switch_subtitle(&api, &japanese.url, Some(3))
        .await
        .unwrap();
    assert!(burned_in.url.contains("AudioStreamIndex=2"));
    assert!(burned_in.url.contains("SubtitleStreamIndex=3"));
    assert_eq!(
        crate::servers_playback::burn_in_subtitles(Some(&burned_in.url))
            .iter()
            .filter(|track| track.selected)
            .map(|track| track.index)
            .collect::<Vec<_>>(),
        vec![3]
    );
    let english = crate::servers_playback::switch_audio(&api, &burned_in.url, 1)
        .await
        .unwrap();
    assert!(english.url.contains("AudioStreamIndex=1"));
    assert!(english.url.contains("SubtitleStreamIndex=3"));
    let cleared = crate::servers_playback::switch_subtitle(&api, &english.url, None)
        .await
        .unwrap();
    assert!(cleared.url.contains("AudioStreamIndex=1"));
    assert!(
        crate::servers_playback::burn_in_subtitles(Some(&cleared.url))
            .iter()
            .all(|track| !track.selected)
    );
    crate::servers_playback::stop(Some(&cleared.url));
}

#[tokio::test]
async fn newer_resume_position_uses_server_watch_state() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider.user_states.lock().unwrap().insert(
        "42".into(),
        vec![ServerUserState {
            video_id: "srv1:cfake:42".into(),
            position_ms: 30_000,
            duration_ms: 60_000,
            played: false,
            last_played_epoch_ms: Some(5_000),
            season: None,
            episode: None,
            title: None,
        }],
    );
    let connection = install(&api, provider, "cfake", vec![movies(), shows()]);
    let prepared = crate::servers_playback::prepare(&api, server_stream(&connection.id, "42"))
        .await
        .unwrap();
    let url = prepared.url.unwrap();
    assert_eq!(
        crate::servers_playback::newer_resume_position_ms(&api, Some(&url), None).await,
        Some(30_000)
    );
    assert_eq!(
        crate::servers_playback::newer_resume_position_ms(&api, Some(&url), Some(4_000)).await,
        Some(30_000)
    );
    assert_eq!(
        crate::servers_playback::newer_resume_position_ms(&api, Some(&url), Some(5_000)).await,
        None
    );
    assert_eq!(
        crate::servers_playback::newer_resume_position_ms(&api, Some("https://other.example/7"), None).await,
        None
    );
    crate::servers_playback::stop(Some(&url));
}

#[tokio::test]
async fn watched_mirrors_catalog_marks_and_applies_server_items() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    ServerMatcher::shared().clear();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider.indexed_ids.lock().unwrap().insert(
        "42".into(),
        TrackingExternalIds {
            imdb: Some("tt0111161".into()),
            ..Default::default()
        },
    );
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    assert!(set_catalog_metadata(&api, &connection.id, true));
    let catalog_item = WatchedItem::new("tt0111161", "movie", "Movie", None, None);
    let handle = crate::servers_watched::mirror(
        &api,
        None,
        &tokio::runtime::Handle::current(),
        1,
        &[catalog_item],
        true,
    )
    .unwrap()
    .unwrap();
    handle.await.unwrap();
    assert_eq!(
        *provider.played_changes.lock().unwrap(),
        vec![("42".to_string(), true)]
    );
    let encoded = ServerItemRef {
        connection_id: connection.id.clone(),
        item_id: "43".into(),
    }
    .encode();
    let server_item = WatchedItem::new(&encoded, "movie", "Item 43", None, None);
    assert!(
        crate::servers_watched::mirror(
            &api,
            None,
            &tokio::runtime::Handle::current(),
            1,
            std::slice::from_ref(&server_item),
            true,
        )
        .unwrap()
        .is_none()
    );
    crate::servers_watched::apply(&api, None, 1, &[server_item], true).await;
    assert!(
        provider
            .played_changes
            .lock()
            .unwrap()
            .contains(&("43".to_string(), true))
    );
}

#[tokio::test]
async fn watched_mirror_starts_from_thread_without_runtime() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    ServerMatcher::shared().clear();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider.indexed_ids.lock().unwrap().insert(
        "42".into(),
        TrackingExternalIds {
            imdb: Some("tt0111161".into()),
            ..Default::default()
        },
    );
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    assert!(set_catalog_metadata(&api, &connection.id, true));
    let runtime = tokio::runtime::Handle::current();
    let worker = std::thread::spawn(move || {
        let item = WatchedItem::new("tt0111161", "movie", "Movie", None, None);
        crate::servers_watched::mirror(&api, None, &runtime, 1, &[item], true)
    });
    let handle = worker.join().unwrap().unwrap().unwrap();
    handle.await.unwrap();
    assert_eq!(
        *provider.played_changes.lock().unwrap(),
        vec![("42".to_string(), true)]
    );
}

#[tokio::test]
async fn failed_server_watched_write_unmarks_locally_and_stops_batches() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider.failing_played.lock().unwrap().insert("1".to_string());
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let first_id = ServerItemRef {
        connection_id: connection.id.clone(),
        item_id: "1".into(),
    }
    .encode();
    let first = WatchedItem::new(&first_id, "movie", "Item 1", None, None);
    crate::watched::mark_watched_locally(&api, 1, None, std::slice::from_ref(&first));
    assert!(crate::watched::is_watched(
        &api, 1, &first_id, "movie", None, None
    ));
    crate::servers_watched::apply(&api, None, 1, &[first], true).await;
    assert!(!crate::watched::is_watched(
        &api, 1, &first_id, "movie", None, None
    ));
    provider.played_changes.lock().unwrap().clear();
    let mut targets = Vec::new();
    for index in 1..=8 {
        let reference = ServerItemRef {
            connection_id: connection.id.clone(),
            item_id: index.to_string(),
        };
        let item = WatchedItem::new(&reference.encode(), "movie", "Item", None, None);
        targets.push((reference, item));
    }
    let failed = crate::servers_watched::write(&api, &targets, true).await.unwrap();
    assert_eq!(failed.len(), 3);
    assert_eq!(provider.played_changes.lock().unwrap().len(), 6);
}

#[tokio::test]
async fn user_state_projection_imports_only_when_enabled() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    let connection = install(&api, provider, "cfake", vec![movies()]);
    let encoded = ServerItemRef {
        connection_id: connection.id.clone(),
        item_id: "42".into(),
    }
    .encode();
    let details = nuvio_engines::servers::models::ServerItemDetails {
        meta: MetaDetails {
            id: encoded.clone(),
            kind: "movie".into(),
            name: "Item 42".into(),
            ..Default::default()
        },
        external_ids: TrackingExternalIds::default(),
        user_states: vec![ServerUserState {
            video_id: format!("srv1:{}:42", connection.id),
            position_ms: 30_000,
            duration_ms: 60_000,
            played: false,
            last_played_epoch_ms: Some(5_000),
            season: None,
            episode: None,
            title: None,
        }],
    };
    crate::servers_watched::apply_user_state_projection(&api, None, 1, &details);
    assert!(
        crate::watch_progress::load(&api, 1)
            .entries()
            .iter()
            .all(|entry| entry.video_id != format!("srv1:{}:42", connection.id))
    );
    assert!(set_import_watch_state(&api, &connection.id, true));
    crate::servers_watched::apply_user_state_projection(&api, None, 1, &details);
    let entries = crate::watch_progress::load(&api, 1).entries();
    let imported = entries
        .iter()
        .find(|entry| entry.video_id == format!("srv1:{}:42", connection.id))
        .unwrap();
    assert_eq!(imported.last_position_ms, 30_000);
}

#[tokio::test]
async fn watched_mirror_maps_movies_and_episodes_to_server_items() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    ServerMatcher::shared().clear();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider.indexed_ids.lock().unwrap().insert(
        "42".into(),
        TrackingExternalIds {
            imdb: Some("tt0111161".into()),
            ..Default::default()
        },
    );
    provider.indexed_ids.lock().unwrap().insert(
        "500".into(),
        TrackingExternalIds {
            imdb: Some("tt0944947".into()),
            ..Default::default()
        },
    );
    provider.episodes.lock().unwrap().insert(
        (1, 2),
        ServerEpisode {
            item_id: "501".into(),
            premiere_date: None,
        },
    );
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    assert!(set_catalog_metadata(&api, &connection.id, true));
    let movie = WatchedItem::new("tt0111161", "movie", "Movie", None, None);
    let mut episode = WatchedItem::new("tt0944947", "series", "Show", Some(1), Some(2));
    episode.video_id = Some("tt0944947:1:2".into());
    let unmatched = WatchedItem::new("tt9999999", "movie", "Missing", None, None);
    let handle = crate::servers_watched::mirror(
        &api,
        None,
        &tokio::runtime::Handle::current(),
        1,
        &[movie, episode, unmatched],
        true,
    )
    .unwrap()
    .unwrap();
    handle.await.unwrap();
    let mut played = provider.played_changes.lock().unwrap().clone();
    played.sort();
    assert_eq!(played, vec![("42".to_string(), true), ("501".to_string(), true)]);
}

#[tokio::test]
async fn failed_episode_watched_write_resyncs_the_series_item() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider.failing_played.lock().unwrap().insert("ep2".into());
    let connection = install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let series_ref = ServerItemRef {
        connection_id: connection.id.clone(),
        item_id: "show".into(),
    }
    .encode();
    let episode_ref = ServerItemRef {
        connection_id: connection.id.clone(),
        item_id: "ep2".into(),
    }
    .encode();
    let mut item = WatchedItem::new(&series_ref, "series", "Show", Some(1), Some(2));
    item.video_id = Some(episode_ref);
    crate::servers_watched::apply(&api, None, 1, &[item], true).await;
    assert_eq!(
        *provider.details_requests.lock().unwrap(),
        vec!["show".to_string()]
    );
    assert!(
        provider
            .played_changes
            .lock()
            .unwrap()
            .contains(&("ep2".to_string(), true))
    );
}

#[tokio::test]
async fn user_state_projection_marks_and_unmarks_watched_state() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    let connection = install(&api, provider, "cfake", vec![movies()]);
    assert!(set_import_watch_state(&api, &connection.id, true));
    let encoded = ServerItemRef {
        connection_id: connection.id.clone(),
        item_id: "42".into(),
    }
    .encode();
    let mut details = nuvio_engines::servers::models::ServerItemDetails {
        meta: MetaDetails {
            id: encoded.clone(),
            kind: "movie".into(),
            name: "Item 42".into(),
            ..Default::default()
        },
        external_ids: TrackingExternalIds::default(),
        user_states: vec![ServerUserState {
            video_id: encoded.clone(),
            position_ms: 0,
            duration_ms: 60_000,
            played: true,
            last_played_epoch_ms: Some(5_000),
            season: None,
            episode: None,
            title: None,
        }],
    };
    crate::servers_watched::apply_user_state_projection(&api, None, 1, &details);
    assert!(crate::watched::is_watched(&api, 1, &encoded, "movie", None, None));
    details.user_states[0].played = false;
    crate::servers_watched::apply_user_state_projection(&api, None, 1, &details);
    assert!(!crate::watched::is_watched(
        &api, 1, &encoded, "movie", None, None
    ));
}

#[tokio::test]
async fn server_search_returns_sections() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider.search_items.lock().unwrap().push(ServerTitle {
        preview: MetaPreview {
            id: "srv1:cfake:42".into(),
            kind: "movie".into(),
            name: "The Matrix".into(),
            ..Default::default()
        },
        external_ids: TrackingExternalIds::default(),
    });
    let connection = install(&api, provider, "cfake", vec![movies()]);
    let sections = crate::servers_search::search(&api, "matrix").await.unwrap();
    let section = sections.single();
    assert_eq!(section.connection_name, connection.name);
    assert_eq!(section.kind, "movie");
    assert_eq!(section.items.single().name, "The Matrix");
}

#[tokio::test]
async fn server_search_targets_each_kind_once_and_mixed_libraries_serve_both() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider.search_items.lock().unwrap().push(ServerTitle {
        preview: MetaPreview {
            id: "srv1:cfake:7".into(),
            kind: "series".into(),
            name: "Item 7".into(),
            ..Default::default()
        },
        external_ids: TrackingExternalIds::default(),
    });
    install(&api, provider.clone(), "cfake", vec![movies(), shows()]);
    let sections = crate::servers_search::search(&api, "item").await.unwrap();
    assert_eq!(sections.len(), 2);
    let calls = provider.searches.lock().unwrap().clone();
    assert_eq!(
        calls,
        vec![
            (ServerMediaKind::Movie, vec!["10".to_string()]),
            (ServerMediaKind::Series, vec!["20".to_string()]),
        ]
    );

    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider.search_items.lock().unwrap().push(ServerTitle {
        preview: MetaPreview {
            id: "srv1:cmixed:7".into(),
            kind: "movie".into(),
            name: "Mixed Item".into(),
            ..Default::default()
        },
        external_ids: TrackingExternalIds::default(),
    });
    let mixed = ServerLibrary {
        id: "90".into(),
        name: "Everything".into(),
        kind: ServerMediaKind::Mixed,
        selected: true,
    };
    install(&api, provider.clone(), "cmixed", vec![mixed]);
    let sections = crate::servers_search::search(&api, "item").await.unwrap();
    assert_eq!(sections.len(), 2);
    let calls = provider.searches.lock().unwrap().clone();
    assert_eq!(
        calls,
        vec![
            (ServerMediaKind::Movie, vec!["90".to_string()]),
            (ServerMediaKind::Series, vec!["90".to_string()]),
        ]
    );
}

/// SRC-05: every target is returned, empty or failed, as upstream counts each loader
/// (`SearchRepository.kt:140-150,205-219`).
#[tokio::test]
async fn server_search_keeps_empty_and_failed_targets() {
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider
        .failing_libraries
        .lock()
        .unwrap()
        .insert("20".to_string());
    install(&api, provider, "cfake", vec![movies(), shows()]);
    let sections = crate::servers_search::search(&api, "nothing").await.unwrap();
    assert_eq!(sections.len(), 2);
    assert_eq!(sections[0].kind, "movie");
    assert!(sections[0].items.is_empty());
    assert_eq!(sections[0].error, None);
    assert_eq!(sections[1].kind, "series");
    assert_eq!(sections[1].error.as_deref(), Some("UNREACHABLE"));
}

fn meta_addon(id: &str, prefixes: &[&str]) -> AddonManifest {
    AddonManifest {
        id: id.to_string(),
        name: id.to_string(),
        description: String::new(),
        version: "1".into(),
        logo_url: None,
        resources: vec![AddonResource {
            name: "meta".into(),
            types: vec!["movie".into(), "series".into()],
            id_prefixes: prefixes.iter().map(|prefix| (*prefix).to_string()).collect(),
        }],
        types: vec!["movie".into(), "series".into()],
        id_prefixes: prefixes.iter().map(|prefix| (*prefix).to_string()).collect(),
        catalogs: Vec::new(),
        behavior_hints: Default::default(),
        transport_url: format!("https://{id}.example/manifest.json"),
    }
}

#[test]
fn catalog_preview_follows_installed_meta_addons_and_keeps_collections() {
    let title = ServerTitle {
        preview: MetaPreview {
            id: "srv1:c1:7".into(),
            kind: "series".into(),
            name: "Show".into(),
            ..Default::default()
        },
        external_ids: TrackingExternalIds {
            imdb: Some("tt1".into()),
            tmdb: Some(2),
            kitsu: Some(3),
            ..Default::default()
        },
    };
    let kitsu = meta_addon("kitsu", &["kitsu:"]);
    let cinemeta = meta_addon("cinemeta", &["tt"]);
    assert_eq!(
        crate::servers_catalog::catalog_preview(title.clone(), &[kitsu.clone(), cinemeta.clone()]).id,
        "kitsu:3"
    );
    assert_eq!(
        crate::servers_catalog::catalog_preview(title.clone(), &[cinemeta.clone(), kitsu.clone()]).id,
        "tt1"
    );
    let mal = meta_addon("mal", &["mal:"]);
    assert_eq!(
        crate::servers_catalog::catalog_preview(title.clone(), &[mal]).id,
        "tmdb:2"
    );
    let mut without_kitsu = title.clone();
    without_kitsu.external_ids.kitsu = None;
    without_kitsu.external_ids.imdb = None;
    without_kitsu.external_ids.tmdb = None;
    assert_eq!(
        crate::servers_catalog::catalog_preview(without_kitsu, &[]).id,
        "srv1:c1:7"
    );
    let collection = ServerTitle {
        preview: MetaPreview {
            id: "srv1:c1:popular".into(),
            kind: "collection".into(),
            name: "Popular".into(),
            ..Default::default()
        },
        external_ids: TrackingExternalIds {
            imdb: Some("tt1".into()),
            ..Default::default()
        },
    };
    assert_eq!(
        crate::servers_catalog::catalog_preview(collection, &[cinemeta]).id,
        "srv1:c1:popular"
    );
}

trait SingleExt<T> {
    fn single(self) -> T;
}
impl<T> SingleExt<T> for Vec<T> {
    fn single(mut self) -> T {
        assert_eq!(self.len(), 1, "expected exactly one item");
        self.remove(0)
    }
}

/// A local addon that serves its manifest and one stream answer, then stops listening; returns
/// how many requests it answered.
fn serve_stream_addon() -> (String, std::thread::JoinHandle<usize>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let manifest = format!(
        r#"{{"id":"org.fixture.streams","name":"Fixture","version":"1","resources":["stream"],"types":["movie"],"idPrefixes":["tt"],"transportUrl":"{base}/manifest.json"}}"#
    );
    let handle = std::thread::spawn(move || {
        let mut served = 0;
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 4096];
            let read = stream.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let body = if request.contains("/stream/") {
                r#"{"streams":[{"name":"Fixture 1080p","url":"http://127.0.0.1:9/fixture.mkv"}]}"#.to_string()
            } else {
                manifest.clone()
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            served += 1;
        }
        served
    });
    (base, handle)
}

/// STR-09 / STR-18: one shared search asks the local addon and the media server once; a second
/// screen (the fallback, auto-play, the Streams screen) joins it, and its groups list the server
/// after the addons in `orderAddonStreams` order.
#[tokio::test]
async fn shared_stream_search_queries_addons_and_media_servers_once() {
    use crate::stream_search::{
        SearchMerge, StreamSearchSessions, StreamSearchTargets, launch_stream_search_tasks,
    };
    let _guard = test_lock().lock().await;
    reset_test_runtime();
    ServerMatcher::shared().clear();
    let dir = tempfile::tempdir().unwrap();
    let api = api_state(dir.path());
    let provider = Arc::new(FakeProvider::default());
    provider.indexed_ids.lock().unwrap().insert(
        "42".into(),
        TrackingExternalIds {
            imdb: Some("tt0111161".into()),
            ..Default::default()
        },
    );
    let connection = install(&api, provider, "cfake", vec![movies(), shows()]);
    let (base, addon_server) = serve_stream_addon();
    api.repository()
        .install(&api.client, &format!("{base}/manifest.json"), true)
        .await
        .unwrap();

    let targets = StreamSearchTargets {
        kind: "movie".into(),
        video_id: "tt0111161".into(),
        season: None,
        episode: None,
        stream_addons: crate::stream_search::installed_stream_targets(&api, "movie", "tt0111161"),
        server_sources: crate::servers_streams::server_sources(&api, "movie", "tt0111161", None, None),
        plugin_groups: Vec::new(),
        usenet_source: None,
        debrid_configuration: "none".into(),
    };
    assert_eq!(targets.stream_addons.len(), 1);
    assert_eq!(targets.server_sources.len(), 1);
    let addon_id = targets.stream_addons[0].addon_id.clone();
    let server_id = format!("server:{}", connection.id);
    let store = StreamSearchSessions::new();
    let key = targets.key(api.profile());
    let (mut merge, mut groups) = SearchMerge::new(&targets);
    let apis = Arc::new(nuvio_engines::debrid::provider_apis::DebridProviderApis::new(
        HttpClient::new(NetConfig::default()).unwrap(),
        Default::default(),
    ));
    let mut search = {
        let api = Arc::clone(&api);
        store.search(key.clone(), false, move |reporter| {
            launch_stream_search_tasks(api, apis, targets, false, reporter)
        })
    };
    while let Some(completion) = search.next().await {
        merge.apply(&mut groups, (*completion).clone());
    }
    let ids: Vec<&str> = groups.iter().map(|group| group.addon_id.as_str()).collect();
    assert_eq!(ids, [addon_id.as_str(), server_id.as_str()]);
    assert_eq!(groups[0].streams[0].name.as_deref(), Some("Fixture 1080p"));
    assert_eq!(groups[0].streams[0].addon_id, addon_id);
    assert_eq!(
        groups[1].streams[0].server_target.as_ref().unwrap().item.item_id,
        "42",
        "the media server's candidate is in the shared search"
    );
    assert_eq!(addon_server.join().unwrap(), 2, "manifest and one stream request");

    // A second screen joins the held search: no new request, the same results.
    let mut joined = store.search(key, false, |_| panic!("the held search is reused"));
    let mut count = 0;
    while joined.next().await.is_some() {
        count += 1;
    }
    assert_eq!(count, 2);
}
