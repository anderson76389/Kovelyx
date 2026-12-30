//! Remaining `MediaBrowser*Test.kt` cases ported for the MediaBrowser provider.

use super::*;

fn provider<const EMBY: bool>() -> MediaBrowserProvider<EMBY> {
    MediaBrowserProvider::new(
        HttpClient::new(nuvio_net::NetConfig::default()).unwrap(),
        "d1".into(),
    )
}

fn session(provider_id: &str, address: &str) -> ServerSession {
    ServerSession {
        connection: super::super::models::ServerConnection {
            id: "cabc".into(),
            provider_id: provider_id.into(),
            name: "Home".into(),
            address: address.into(),
            remote_server_id: "s1".into(),
            remote_user_id: "u1".into(),
            user_name: "viewer".into(),
            credential_ref: "k1".into(),
            libraries: vec![ServerLibrary {
                id: "lib1".into(),
                name: "Movies".into(),
                kind: ServerMediaKind::Movie,
                selected: true,
            }],
            enabled: true,
            use_catalog_metadata: false,
            import_watch_state: false,
        },
        token: "secret".into(),
    }
}

fn session_with_libraries(provider_id: &str, address: &str, libraries: Vec<ServerLibrary>) -> ServerSession {
    let mut session = session(provider_id, address);
    session.connection.libraries = libraries;
    session
}

fn movie_library() -> ServerLibrary {
    ServerLibrary {
        id: "lib1".into(),
        name: "Movies".into(),
        kind: ServerMediaKind::Movie,
        selected: true,
    }
}

fn playback_request(
    item_id: &str,
    media_source_id: Option<&str>,
    capabilities: ServerPlayerCapabilities,
) -> ServerPlaybackRequest {
    ServerPlaybackRequest {
        target: ServerPlaybackTarget {
            item: super::super::models::ServerItemRef {
                connection_id: "cabc".into(),
                item_id: item_id.into(),
            },
            media_source_id: media_source_id.map(str::to_string),
        },
        capabilities,
        audio_stream_index: None,
        subtitle_stream_index: None,
    }
}

fn direct_capabilities() -> ServerPlayerCapabilities {
    ServerPlayerCapabilities {
        direct_play_all: true,
        allow_direct_play: true,
    }
}

fn serve_http(responses: Vec<(u16, String)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for (status, body) in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            loop {
                let n = stream.read(&mut tmp).unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(marker) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..marker]);
                    let content_length = head
                        .lines()
                        .find_map(|line| {
                            let lower = line.to_ascii_lowercase();
                            lower
                                .strip_prefix("content-length:")
                                .and_then(|value| value.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if buf.len() >= marker + 4 + content_length {
                        break;
                    }
                }
            }
            seen.push(String::from_utf8_lossy(&buf).into_owned());
            let response = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        }
        seen
    });
    (base, handle)
}

fn request_line(request: &str) -> &str {
    request.lines().next().unwrap_or("")
}

fn request_body(request: &str) -> &str {
    request.split_once("\r\n\r\n").map(|(_, body)| body).unwrap_or("")
}

fn header_value(request: &str, name: &str) -> Option<String> {
    request.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name).then(|| value.trim().to_string())
    })
}

fn detail_movie() -> BaseItem {
    serde_json::from_str(
        r#"{
          "Id": "f1c9a0",
          "Name": "Director's Cut",
          "Type": "Movie",
          "ProductionYear": 2007,
          "CommunityRating": 7.84,
          "RunTimeTicks": 72000000000,
          "ProviderIds": {"Imdb": "tt0111161", "Tmdb": "278", "Tvdb": null},
          "ImageTags": {"Primary": "p1"},
          "BackdropImageTags": ["b1"],
          "MediaSources": [
            {"Id": "ms1", "Name": "4K Remux", "Path": "/media/movie.mkv", "Container": "mkv", "Size": 50000000000,
             "MediaStreams": [{"Type": "Video", "Width": 3840, "Height": 1600, "DisplayTitle": "4K HEVC HDR"}]},
            {"Id": "ms2", "Name": "1080p", "Path": "/media/movie-1080p.mp4", "Container": "mp4"}
          ]
        }"#,
    )
    .unwrap()
}

#[test]
fn strips_api_path_from_addresses() {
    assert_eq!(
        normalize_server_address("https://media.example.com/emby/web/index.html", "/emby").as_deref(),
        Some("https://media.example.com")
    );
    assert_eq!(
        normalize_server_address("http://host:8096/EMBY/", "/emby").as_deref(),
        Some("http://host:8096")
    );
    assert_eq!(
        normalize_server_address("https://media.example.com/emby", "/emby").as_deref(),
        Some("https://media.example.com")
    );
}

#[test]
fn rejects_invalid_addresses() {
    assert_eq!(normalize_server_address("", ""), None);
    assert_eq!(normalize_server_address("ftp://host", ""), None);
    assert_eq!(normalize_server_address("https://user:secret@host", ""), None);
}

#[test]
fn preserves_reverse_proxy_base_path_and_rejects_bad_urls() {
    assert_eq!(
        build_url(
            "https://media.example.com/jellyfin",
            &format!("/Items/{}", path_segment("abc")),
            &[("userId".into(), Some("u1".into()))],
        )
        .unwrap(),
        "https://media.example.com/jellyfin/Items/abc?userId=u1"
    );
    assert_eq!(path_segment("a b"), "a%20b");
    assert_eq!(path_segment("a/b"), "a%2Fb");
    assert!(build_url("not a url", "/x", &[]).is_err());
    assert!(build_url("https://example.com", "x", &[]).is_err());
    assert!(build_url("ftp://example.com", "/x", &[]).is_err());
}

#[test]
fn requires_supported_jellyfin_version() {
    let jellyfin = provider::<false>();
    for version in ["10.9.0", "10.10.7", "10.11.0-rc1", "11.0.0"] {
        assert!(jellyfin.is_supported_version(Some(version)));
    }
    for version in ["10.8.13", "4.8.10.0"] {
        assert!(!jellyfin.is_supported_version(Some(version)));
    }
    assert!(!jellyfin.is_supported_version(None));
}

#[test]
fn requires_supported_emby_server() {
    let emby = provider::<true>();
    for version in ["4.7.0.0", "4.8.10.0", "4.9.1.2"] {
        assert!(emby.is_supported_version(Some(version)));
    }
    assert!(!emby.is_supported_version(Some("4.6.7.0")));
    let jellyfin = PublicInfo {
        version: Some("10.10.7".into()),
        product_name: Some("Jellyfin Server".into()),
        ..PublicInfo::default()
    };
    assert!(!emby.is_supported(&jellyfin));
    assert!(!emby.is_supported(&PublicInfo::default()));
}

#[test]
fn maps_preview_with_native_identity_and_unauthenticated_artwork() {
    let movie = detail_movie();
    let mapper = MediaBrowserMapper::new("https://media.example.com/jellyfin", "cabc");
    let preview = mapper.preview(&movie).unwrap();
    assert_eq!(
        super::super::models::ServerItemRef::parse(Some(&preview.id)),
        Some(super::super::models::ServerItemRef {
            connection_id: "cabc".into(),
            item_id: "f1c9a0".into(),
        })
    );
    assert_eq!(preview.kind, "movie");
    assert_eq!(preview.name, "Director's Cut");
    assert_eq!(preview.release_info.as_deref(), Some("2007"));
    assert_eq!(preview.imdb_rating.as_deref(), Some("7.8"));
    let poster = preview.poster.unwrap();
    assert!(poster.starts_with("https://media.example.com/jellyfin/Items/f1c9a0/Images/Primary?tag=p1"));
    assert!(!poster.contains("api_key"));
}

#[test]
fn keeps_external_ids_separate_from_native_id() {
    let movie = detail_movie();
    let ids = external_ids(&movie);
    assert_eq!(ids.imdb.as_deref(), Some("tt0111161"));
    assert_eq!(ids.tmdb, Some(278));
    assert_eq!(ids.tvdb, None);
    let mapper = MediaBrowserMapper::new("https://media.example.com/jellyfin", "cabc");
    assert_eq!(mapper.details(&movie, &[]).imdb_id.as_deref(), Some("tt0111161"));
}

#[test]
fn lists_every_version_as_candidate() {
    let movie = detail_movie();
    let mapper = MediaBrowserMapper::new("https://media.example.com/jellyfin", "cabc");
    let candidates = mapper.candidates(&movie);
    assert_eq!(
        candidates
            .iter()
            .filter_map(|candidate| candidate.target.media_source_id.clone())
            .collect::<Vec<_>>(),
        vec!["ms1", "ms2"]
    );
    assert_eq!(candidates[0].title, "4K Remux");
    assert_eq!(candidates[0].filename.as_deref(), Some("movie.mkv"));
}

#[test]
fn skips_versions_that_cannot_play() {
    let movie = detail_movie();
    let mapper = MediaBrowserMapper::new("https://media.example.com/jellyfin", "cabc");
    let notice = MediaSource {
        id: "notice".into(),
        kind: Some("Placeholder".into()),
        name: Some("Notice".into()),
        ..MediaSource::default()
    };
    let mut with_notice = movie;
    with_notice.media_sources.push(notice.clone());
    assert_eq!(mapper.candidates(&with_notice).len(), 2);
    with_notice.media_sources = vec![notice];
    assert!(mapper.candidates(&with_notice).is_empty());
}

#[test]
fn missing_items_have_no_candidates() {
    let mut movie = detail_movie();
    movie.location_type = Some("Virtual".into());
    let mapper = MediaBrowserMapper::new("https://media.example.com/jellyfin", "cabc");
    assert!(mapper.candidates(&movie).is_empty());
}

#[test]
fn maps_episodes_with_native_ids_and_availability() {
    let episode: BaseItem = serde_json::from_str(
        r#"{"Id": "e42", "Name": "Pilot", "Type": "Episode", "ParentIndexNumber": 0, "IndexNumber": 1, "LocationType": "Virtual"}"#,
    )
    .unwrap();
    let mapper = MediaBrowserMapper::new("https://media.example.com/jellyfin", "cabc");
    let video = mapper.video(&episode);
    assert_eq!(video.id, "srv1:cabc:e42");
    assert_eq!(video.season, Some(0));
    assert_eq!(video.episode, Some(1));
    assert!(!video.available);
}

#[test]
fn maps_collections_and_collection_libraries() {
    let mut movie = detail_movie();
    let mapper = MediaBrowserMapper::new("https://media.example.com/jellyfin", "cabc");
    movie.kind = Some("BoxSet".into());
    assert_eq!(mapper.preview(&movie).unwrap().kind, "collection");
    movie.kind = Some("Folder".into());
    assert_eq!(mapper.preview(&movie).unwrap().kind, "collection");
    assert_eq!(
        library_kind(Some("boxsets"), None),
        Some(ServerMediaKind::Collection)
    );
    assert_eq!(library_kind(Some("music"), None), None);
    assert_eq!(
        library_kind(None, Some("CollectionFolder")),
        Some(ServerMediaKind::Mixed)
    );
    assert_eq!(
        library_kind(Some("mixed"), Some("CollectionFolder")),
        Some(ServerMediaKind::Mixed)
    );
    assert_eq!(library_kind(None, Some("UserView")), None);
}

#[test]
fn reads_every_known_provider_id() {
    let mut movie = detail_movie();
    movie.provider_ids = [
        ("Imdb".to_string(), Some("tt1".to_string())),
        ("AniList".to_string(), Some("21".to_string())),
        ("Kitsu".to_string(), Some("7442".to_string())),
        ("MyAnimeList".to_string(), Some("5114".to_string())),
        ("Zap2It".to_string(), Some("EP1".to_string())),
    ]
    .into_iter()
    .collect();
    let ids = external_ids(&movie);
    assert_eq!(ids.imdb.as_deref(), Some("tt1"));
    assert_eq!(ids.anilist, Some(21));
    assert_eq!(ids.kitsu, Some(7442));
    assert_eq!(ids.mal, Some(5114));
    assert_eq!(ids.trakt, None);
}

#[test]
fn ignores_unsupported_item_types() {
    let mut movie = detail_movie();
    movie.kind = Some("MusicAlbum".into());
    let mapper = MediaBrowserMapper::new("https://media.example.com/jellyfin", "cabc");
    assert!(mapper.preview(&movie).is_none());
}

#[tokio::test]
async fn emby_streams_through_api_root() {
    let (base, server) = serve_http(vec![(
        200,
        r#"{"PlaySessionId": "ps1", "MediaSources": [{"Id": "ms1", "SupportsDirectPlay": true,
           "MediaStreams": [{"Type": "Subtitle", "Language": "eng", "DeliveryMethod": "External",
                             "DeliveryUrl": "/Videos/item1/ms1/Subtitles/3/Stream.srt"}]}]}"#
            .into(),
    )]);
    let emby = provider::<true>();
    let session = session("emby", &base);
    let playback = ServerProvider::prepare_playback(
        &emby,
        &session,
        playback_request("item1", Some("ms1"), direct_capabilities()),
    )
    .await
    .unwrap();
    assert!(
        playback
            .url
            .starts_with(&format!("{base}/emby/Videos/item1/stream?static=true"))
    );
    assert!(playback.url.ends_with("&api_key=secret"));
    assert_eq!(playback.subtitles.len(), 1);
    assert_eq!(
        playback.subtitles[0].url,
        format!("{base}/emby/Videos/item1/ms1/Subtitles/3/Stream.srt?api_key=secret")
    );
    server.join().unwrap();
}

#[test]
fn leaves_embedded_subtitles_to_the_player() {
    let jellyfin = provider::<false>();
    let session = session("jellyfin", "https://media.example.com/jellyfin");
    let request = playback_request("item1", Some("ms1"), direct_capabilities());
    let info = PlaybackInfoResult {
        media_sources: vec![MediaSource {
            id: "ms1".into(),
            supports_direct_play: true,
            media_streams: vec![
                MediaStream {
                    kind: Some("Subtitle".into()),
                    index: Some(2),
                    codec: Some("subrip".into()),
                    language: Some("eng".into()),
                    delivery_method: Some("Embed".into()),
                    ..MediaStream::default()
                },
                MediaStream {
                    kind: Some("Subtitle".into()),
                    index: Some(3),
                    codec: Some("subrip".into()),
                    language: Some("spa".into()),
                    is_external: true,
                    delivery_method: Some("External".into()),
                    delivery_url: Some("/Videos/item1/ms1/Subtitles/3/0/Stream.srt".into()),
                    ..MediaStream::default()
                },
            ],
            ..MediaSource::default()
        }],
        ..PlaybackInfoResult::default()
    };
    let playback = jellyfin.playback_session(&session, &request, info, "d1").unwrap();
    assert_eq!(playback.subtitles.len(), 1);
    assert_eq!(playback.subtitles[0].language, "spa");
}

#[tokio::test]
async fn emby_cannot_lookup_without_supported_ids() {
    let (base, server) = serve_http(vec![]);
    let emby = provider::<true>();
    let session = session("emby", &base);
    let query = ServerTitleQuery {
        ids: TrackingExternalIds {
            kitsu: Some(1),
            ..Default::default()
        },
        name: Some("Show".into()),
        year: None,
        original_name: None,
    };
    let found = ServerProvider::lookup_title(&emby, &session, &movie_library(), query)
        .await
        .unwrap();
    assert!(found.is_none());
    assert!(server.join().unwrap().is_empty());
}

#[tokio::test]
async fn jellyfin_looks_up_title_by_name() {
    let (base, server) = serve_http(vec![(
        200,
        r#"{"Items": [{"Id": "m1", "ProductionYear": 1979, "ProviderIds": {"Imdb": "tt0078788"}}]}"#.into(),
    )]);
    let jellyfin = provider::<false>();
    let session = session("jellyfin", &base);
    let library = movie_library();
    let ids = TrackingExternalIds {
        imdb: Some("tt0078788".into()),
        ..Default::default()
    };
    let found = ServerProvider::lookup_title(
        &jellyfin,
        &session,
        &library,
        ServerTitleQuery {
            ids: ids.clone(),
            name: Some("Apocalypse Now".into()),
            year: Some(1979),
            original_name: None,
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        found,
        vec![ServerIndexEntry {
            item_id: "m1".into(),
            ids,
            year: Some(1979),
        }]
    );
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 1);
    let line = request_line(&requests[0]);
    assert!(line.starts_with("GET /Items?"));
    assert!(line.contains("userId=u1"));
    assert!(line.contains("searchTerm=Apocalypse+Now"));
    assert!(line.contains("parentId=lib1"));
    assert!(line.contains("limit=20"));
    assert!(!line.contains("anyProviderIdEquals"));
    let found = ServerProvider::lookup_title(
        &jellyfin,
        &session,
        &library,
        ServerTitleQuery {
            ids: TrackingExternalIds {
                imdb: Some("tt0078788".into()),
                ..Default::default()
            },
            name: None,
            year: None,
            original_name: None,
        },
    )
    .await
    .unwrap();
    assert!(found.is_none());
}

#[tokio::test]
async fn emby_asks_once_whatever_the_original_title() {
    let (base, server) = serve_http(vec![(200, r#"{"Items": []}"#.into())]);
    let emby = provider::<true>();
    let session = session("emby", &base);
    let found = ServerProvider::lookup_title(
        &emby,
        &session,
        &movie_library(),
        ServerTitleQuery {
            ids: TrackingExternalIds {
                imdb: Some("tt1675434".into()),
                ..Default::default()
            },
            name: Some("The Intouchables".into()),
            year: Some(2011),
            original_name: Some("Intouchables".into()),
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert!(found.is_empty());
    assert_eq!(server.join().unwrap().len(), 1);
}

#[tokio::test]
async fn searches_aio_streams_once_across_its_catalogs() {
    let (base, server) = serve_http(vec![
        (
            200,
            r#"{"ServerName": "Den", "Version": "10.10.7", "aiostreams": {"features": {}}}"#.into(),
        ),
        (
            200,
            r#"{"Items": [{"Id": "m1", "Name": "Heat", "Type": "Movie"}]}"#.into(),
        ),
        (
            200,
            r#"{"Items": [{"Id": "m1", "Name": "Heat", "Type": "Movie"}]}"#.into(),
        ),
    ]);
    let jellyfin = provider::<false>();
    let libraries = vec![
        ServerLibrary {
            id: "lib1".into(),
            name: "Popular".into(),
            kind: ServerMediaKind::Movie,
            selected: true,
        },
        ServerLibrary {
            id: "lib2".into(),
            name: "Trending".into(),
            kind: ServerMediaKind::Movie,
            selected: true,
        },
    ];
    let session = session_with_libraries("jellyfin", &base, libraries.clone());
    let first = ServerProvider::search(
        &jellyfin,
        &session,
        ServerMediaKind::Movie,
        &libraries,
        "heat",
        30,
    )
    .await
    .unwrap();
    ServerProvider::search(
        &jellyfin,
        &session,
        ServerMediaKind::Movie,
        &libraries,
        "heat",
        30,
    )
    .await
    .unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].preview.name, "Heat");
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 3);
    assert_eq!(
        requests
            .iter()
            .filter(|request| request_line(request).contains("/System/Info/Public"))
            .count(),
        1
    );
    let searches: Vec<&String> = requests
        .iter()
        .filter(|request| request_line(request).contains("/Items"))
        .collect();
    assert_eq!(searches.len(), 2);
    for request in searches {
        let line = request_line(request);
        assert!(!line.contains("parentId"));
        assert!(line.contains("searchTerm=heat"));
        assert!(line.contains("includeItemTypes=Movie"));
    }
}

#[tokio::test]
async fn opens_libraries_that_need_a_genre_on_their_first_page() {
    let (base, server) = serve_http(vec![
        (200, r#"{"Items": [], "TotalRecordCount": 0}"#.into()),
        (200, r#"{"Items": [{"Id": "g1", "Name": "Action"}]}"#.into()),
        (
            200,
            r#"{"Items": [{"Id": "m1", "Name": "Heat", "Type": "Movie"}], "TotalRecordCount": 60}"#.into(),
        ),
        (
            200,
            r#"{"Items": [{"Id": "m1", "Name": "Heat", "Type": "Movie"}], "TotalRecordCount": 60}"#.into(),
        ),
    ]);
    let jellyfin = provider::<false>();
    let session = session("jellyfin", &base);
    let library = movie_library();
    let first = ServerProvider::library_page(&jellyfin, &session, &library, 0, 50)
        .await
        .unwrap();
    ServerProvider::library_page(&jellyfin, &session, &library, 50, 50)
        .await
        .unwrap();
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.items[0].preview.name, "Heat");
    assert_eq!(first.total_count, Some(60));
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 4);
    assert_eq!(
        requests
            .iter()
            .filter(|request| request_line(request).contains("/Genres"))
            .count(),
        1
    );
    let genres = requests
        .iter()
        .find(|request| request_line(request).contains("/Genres"))
        .unwrap();
    assert!(request_line(genres).contains("parentId=lib1"));
    assert!(request_line(requests.last().unwrap()).contains("genreIds=g1"));
}

#[tokio::test]
async fn lists_mixed_libraries_with_movies_and_shows() {
    let (base, server) = serve_http(vec![
        (
            200,
            r#"{"Items": [{"Id": "lib1", "Name": "Movies", "Type": "CollectionFolder", "CollectionType": "movies"},
                          {"Id": "lib2", "Name": "Everything", "Type": "CollectionFolder"},
                          {"Id": "lib3", "Name": "Music", "Type": "CollectionFolder", "CollectionType": "music"}]}"#.into(),
        ),
        (
            200,
            r#"{"Items": [{"Id": "m1", "Name": "Heat", "Type": "Movie"}], "TotalRecordCount": 1}"#.into(),
        ),
    ]);
    let jellyfin = provider::<false>();
    let session = session("jellyfin", &base);
    let libraries = ServerProvider::libraries(&jellyfin, &session).await.unwrap();
    ServerProvider::library_page(&jellyfin, &session, libraries.last().unwrap(), 0, 50)
        .await
        .unwrap();
    assert_eq!(
        libraries.iter().map(|library| library.kind).collect::<Vec<_>>(),
        vec![ServerMediaKind::Movie, ServerMediaKind::Mixed]
    );
    let requests = server.join().unwrap();
    assert!(request_line(requests.last().unwrap()).contains("includeItemTypes=Movie%2CSeries"));
}

#[tokio::test]
async fn searches_each_selected_library_on_jellyfin() {
    let (base, server) = serve_http(vec![
        (200, r#"{"ServerName": "Den", "Version": "10.10.7"}"#.into()),
        (
            200,
            r#"{"Items": [{"Id": "m1", "Name": "Heat", "Type": "Movie"}]}"#.into(),
        ),
        (
            200,
            r#"{"Items": [{"Id": "m1", "Name": "Heat", "Type": "Movie"}]}"#.into(),
        ),
    ]);
    let jellyfin = provider::<false>();
    let libraries = vec![
        ServerLibrary {
            id: "lib1".into(),
            name: "Movies".into(),
            kind: ServerMediaKind::Movie,
            selected: true,
        },
        ServerLibrary {
            id: "lib2".into(),
            name: "4K".into(),
            kind: ServerMediaKind::Movie,
            selected: true,
        },
    ];
    let session = session_with_libraries("jellyfin", &base, libraries.clone());
    let results = ServerProvider::search(
        &jellyfin,
        &session,
        ServerMediaKind::Movie,
        &libraries,
        "heat",
        30,
    )
    .await
    .unwrap();
    assert_eq!(results.len(), 1);
    let requests = server.join().unwrap();
    let item_lines: Vec<String> = requests
        .iter()
        .filter(|request| request_line(request).contains("/Items"))
        .map(|request| request_line(request).to_string())
        .collect();
    assert_eq!(item_lines.len(), 2);
    assert!(item_lines.iter().any(|line| line.contains("lib1")));
    assert!(item_lines.iter().any(|line| line.contains("lib2")));
}

#[tokio::test]
async fn jellyfin_uses_query_scoped_routes() {
    let (base, server) = serve_http(vec![(200, r#"{"Items": []}"#.into()), (200, "".into())]);
    let jellyfin = provider::<false>();
    let session = session("jellyfin", &base);
    ServerProvider::libraries(&jellyfin, &session).await.unwrap();
    ServerProvider::set_played(&jellyfin, &session, "i1", true)
        .await
        .unwrap();
    let requests = server.join().unwrap();
    assert!(request_line(&requests[0]).starts_with("GET /UserViews?userId=u1"));
    assert!(request_line(&requests[1]).starts_with("POST /UserPlayedItems/i1?userId=u1"));
    for request in &requests {
        let header = header_value(request, "Authorization").unwrap();
        assert!(header.ends_with("Token=\"secret\""));
        assert!(header_value(request, "X-Emby-Authorization").is_none());
    }
}

#[tokio::test]
async fn offers_every_format_only_to_players_that_decode_everything() {
    let response = r#"{"PlaySessionId": "ps1", "MediaSources": [{"Id": "ms1", "SupportsDirectPlay": true, "TranscodingUrl": "/videos/i1/master.m3u8"}]}"#;
    let (base, server) = serve_http(vec![
        (200, response.into()),
        (200, response.into()),
        (200, response.into()),
    ]);
    let jellyfin = provider::<false>();
    let session = session("jellyfin", &base);
    ServerProvider::prepare_playback(
        &jellyfin,
        &session,
        playback_request("i1", Some("ms1"), direct_capabilities()),
    )
    .await
    .unwrap();
    ServerProvider::prepare_playback(
        &jellyfin,
        &session,
        playback_request(
            "i1",
            Some("ms1"),
            ServerPlayerCapabilities {
                direct_play_all: true,
                allow_direct_play: false,
            },
        ),
    )
    .await
    .unwrap();
    ServerProvider::prepare_playback(
        &jellyfin,
        &session,
        playback_request(
            "i1",
            Some("ms1"),
            ServerPlayerCapabilities {
                direct_play_all: false,
                allow_direct_play: true,
            },
        ),
    )
    .await
    .unwrap();
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 3);
    assert!(request_line(&requests[0]).contains("maxStreamingBitrate=1000000000"));
    assert!(request_body(&requests[0]).contains("\"MaxStreamingBitrate\":1000000000"));
    assert!(request_body(&requests[0]).contains("\"DirectPlayProfiles\":[{\"Type\":\"Video\"}]"));
    assert!(!request_body(&requests[1]).contains("\"DirectPlayProfiles\":[{\"Type\":\"Video\"}]"));
    assert!(!request_body(&requests[2]).contains("\"DirectPlayProfiles\":[{\"Type\":\"Video\"}]"));
    assert!(request_body(&requests[2]).contains("\"AudioCodec\":\"aac,mp3,ac3,eac3,flac,opus,vorbis\""));
}

#[tokio::test]
async fn transcodes_hevc_and_burns_in_image_subtitles() {
    let (base, server) = serve_http(vec![(
        200,
        r#"{"PlaySessionId": "ps1", "MediaSources": [{"Id": "ms1", "TranscodingUrl": "/videos/i1/master.m3u8"}]}"#.into(),
    )]);
    let jellyfin = provider::<false>();
    let session = session("jellyfin", &base);
    let mut request = playback_request(
        "i1",
        Some("ms1"),
        ServerPlayerCapabilities {
            direct_play_all: true,
            allow_direct_play: false,
        },
    );
    request.subtitle_stream_index = Some(3);
    ServerProvider::prepare_playback(&jellyfin, &session, request)
        .await
        .unwrap();
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 1);
    let line = request_line(&requests[0]);
    assert!(line.contains("subtitleStreamIndex=3"));
    let body = request_body(&requests[0]);
    assert!(body.contains("\"SubtitleStreamIndex\":3"));
    assert!(body.contains("\"VideoCodec\":\"hevc,h264\",\"AudioCodec\":\"aac,mp3,ac3\""));
    assert!(body.contains("\"BreakOnNonKeyFrames\":false"));
    assert!(body.contains("{\"Format\":\"pgssub\",\"Method\":\"Encode\"}"));
}

#[tokio::test]
async fn emby_prepares_and_reports_playback_through_api_root() {
    let (base, server) = serve_http(vec![
        (
            200,
            r#"{"PlaySessionId": "ps1", "MediaSources": [{"Id": "ms1", "SupportsDirectPlay": true}]}"#.into(),
        ),
        (200, "".into()),
    ]);
    let emby = provider::<true>();
    let session = session("emby", &base);
    let mut request = playback_request("i1", Some("ms1"), direct_capabilities());
    request.audio_stream_index = Some(2);
    let playback = ServerProvider::prepare_playback(&emby, &session, request)
        .await
        .unwrap();
    ServerProvider::report(
        &emby,
        &session,
        &playback,
        ServerPlaybackEvent {
            event_type: ServerPlaybackEventType::Progress,
            position_ms: 1500,
            is_paused: false,
        },
    )
    .await
    .unwrap();
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 2);
    let info_line = request_line(&requests[0]);
    assert!(info_line.starts_with("POST /emby/Items/i1/PlaybackInfo?"));
    assert!(info_line.contains("userId=u1"));
    assert!(info_line.contains("mediaSourceId=ms1"));
    assert!(info_line.contains("audioStreamIndex=2"));
    let info_body = request_body(&requests[0]);
    assert!(info_body.contains("\"AudioStreamIndex\":2"));
    assert!(info_body.contains("\"IsPlayback\":true"));
    assert!(info_body.contains("{\"Format\":\"subrip\",\"Method\":\"Embed\"}"));
    assert!(info_body.contains("{\"Format\":\"subrip\",\"Method\":\"External\"}"));
    assert!(
        playback
            .url
            .starts_with(&format!("{base}/emby/Videos/i1/stream?static=true"))
    );
    assert!(request_line(&requests[1]).starts_with("POST /emby/Sessions/Playing/Progress"));
    let report_body = request_body(&requests[1]);
    assert!(report_body.contains("\"PositionTicks\":15000000"));
    assert!(report_body.contains("\"EventName\":\"TimeUpdate\""));
    assert!(report_body.contains("\"PlaySessionId\":\"ps1\""));
}
