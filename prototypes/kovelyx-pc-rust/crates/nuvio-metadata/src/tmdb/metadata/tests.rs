use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use nuvio_core::meta::{MetaCompany, MetaDetails, MetaPerson, MetaTrailer, MetaVideo};
use nuvio_net::{HttpClient, NetConfig};

use super::*;

fn empty() -> TmdbEnrichment {
    TmdbEnrichment::default()
}

fn settings() -> TmdbSettings {
    TmdbSettings {
        enabled: true,
        ..TmdbSettings::default()
    }
}

#[test]
fn cached_original_title_reads_enrichment_cache_by_prefix() {
    let service = service("http://127.0.0.1:9");
    assert!(service.cached_original_title("278", "movie").is_none());
    service.enrichment_cache.lock().unwrap().insert(
        "278:movie:en".into(),
        TmdbEnrichment {
            original_title: Some("The Shawshank Redemption".into()),
            ..TmdbEnrichment::default()
        },
    );
    assert_eq!(
        service.cached_original_title("278", "movie").as_deref(),
        Some("The Shawshank Redemption")
    );
    assert!(service.cached_original_title("278", "series").is_none());
}

#[test]
fn build_standalone_meta_maps_tmdb_enrichment_without_addon_meta() {
    let enrichment = TmdbEnrichment {
        localized_title: Some("TMDB Movie".into()),
        description: Some("TMDB description".into()),
        genres: vec!["Adventure".into()],
        backdrop: Some("backdrop".into()),
        logo: Some("logo".into()),
        poster: Some("poster".into()),
        people: vec![MetaPerson {
            name: "Cast Member".into(),
            role: Some("Hero".into()),
            ..MetaPerson::default()
        }],
        director: vec!["Director".into()],
        writer: vec!["Writer".into()],
        release_info: Some("2026-01-01".into()),
        rating: Some(8.4),
        runtime_minutes: Some(105),
        age_rating: Some("PG-13".into()),
        status: Some("Released".into()),
        countries: vec!["US".into(), "GB".into()],
        language: Some("en".into()),
        production_companies: vec![MetaCompany {
            name: "Studio".into(),
            ..MetaCompany::default()
        }],
        ..empty()
    };

    let result = build_standalone_meta("movie", "tmdb:123", 123, &enrichment);

    assert_eq!(result.id, "tmdb:123");
    assert_eq!(result.kind, "movie");
    assert_eq!(result.name, "TMDB Movie");
    assert_eq!(result.description.as_deref(), Some("TMDB description"));
    assert_eq!(result.imdb_rating.as_deref(), Some("8.4"));
    assert_eq!(result.runtime.as_deref(), Some("105m"));
    assert_eq!(result.country.as_deref(), Some("US, GB"));
    assert_eq!(
        result.cast.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["Cast Member"]
    );
    assert_eq!(
        result
            .production_companies
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["Studio"]
    );
    let untitled = build_standalone_meta("movie", "tmdb:5", 5, &empty());
    assert_eq!(untitled.name, "TMDB 5");
}

#[test]
fn apply_enrichment_replaces_enabled_metadata_groups() {
    let base = MetaDetails {
        id: "tt1234567".into(),
        kind: "series".into(),
        name: "Original".into(),
        description: Some("Addon description".into()),
        videos: vec![MetaVideo {
            id: "ep1".into(),
            title: "Episode 1".into(),
            released: Some("2023-12-31T19:00:00Z".into()),
            season: Some(1),
            episode: Some(1),
            ..MetaVideo::default()
        }],
        ..MetaDetails::default()
    };
    let enrichment = TmdbEnrichment {
        localized_title: Some("Localized".into()),
        description: Some("TMDB description".into()),
        genres: vec!["Drama".into(), "Mystery".into()],
        backdrop: Some("https://example.com/backdrop.jpg".into()),
        logo: Some("https://example.com/logo.png".into()),
        poster: Some("https://example.com/poster.jpg".into()),
        people: vec![MetaPerson {
            name: "Person".into(),
            role: Some("Creator".into()),
            ..MetaPerson::default()
        }],
        director: vec!["Director Name".into()],
        release_info: Some("2024-01-01".into()),
        rating: Some(8.4),
        runtime_minutes: Some(52),
        age_rating: Some("TV-MA".into()),
        status: Some("Returning Series".into()),
        countries: vec!["US".into()],
        language: Some("en".into()),
        production_companies: vec![MetaCompany {
            name: "A24".into(),
            ..MetaCompany::default()
        }],
        networks: vec![MetaCompany {
            name: "HBO".into(),
            ..MetaCompany::default()
        }],
        ..empty()
    };
    let episodes = EpisodeMap::from([(
        (1, 1),
        TmdbEpisodeEnrichment {
            title: Some("Pilot".into()),
            overview: Some("Episode overview".into()),
            thumbnail: Some("https://example.com/thumb.jpg".into()),
            air_date: Some("2024-01-01".into()),
            runtime_minutes: Some(58),
            ..TmdbEpisodeEnrichment::default()
        },
    )]);

    let result = apply_enrichment(base, Some(&enrichment), &episodes, &settings(), false);

    assert_eq!(result.name, "Localized");
    assert_eq!(result.description.as_deref(), Some("TMDB description"));
    assert_eq!(result.genres, ["Drama", "Mystery"]);
    assert_eq!(result.imdb_rating.as_deref(), Some("8.4"));
    assert_eq!(result.age_rating.as_deref(), Some("TV-MA"));
    assert_eq!(result.runtime.as_deref(), Some("52m"));
    assert_eq!(result.director, ["Director Name"]);
    assert_eq!(result.production_companies[0].name, "A24");
    assert_eq!(result.networks[0].name, "HBO");
    assert_eq!(result.videos[0].title, "Pilot");
    assert_eq!(result.videos[0].runtime, Some(58));
    assert_eq!(result.videos[0].released.as_deref(), Some("2023-12-31T19:00:00Z"));
}

#[test]
fn apply_enrichment_does_not_replace_episode_release_dates_from_tmdb() {
    let addon_release = "2023-12-31T19:00:00Z";
    let base = MetaDetails {
        id: "tt1234567".into(),
        kind: "series".into(),
        name: "Original".into(),
        videos: vec![MetaVideo {
            id: "ep1".into(),
            title: "Episode 1".into(),
            released: Some(addon_release.into()),
            season: Some(1),
            episode: Some(1),
            ..MetaVideo::default()
        }],
        ..MetaDetails::default()
    };
    let episodes = EpisodeMap::from([(
        (1, 1),
        TmdbEpisodeEnrichment {
            air_date: Some("2024-01-01".into()),
            ..TmdbEpisodeEnrichment::default()
        },
    )]);

    let result = apply_enrichment(base, None, &episodes, &settings(), false);

    assert_eq!(result.videos[0].released.as_deref(), Some(addon_release));
}

#[test]
fn apply_enrichment_does_not_replace_top_level_release_dates_from_tmdb() {
    let base = MetaDetails {
        id: "tt1234567".into(),
        kind: "series".into(),
        name: "Original".into(),
        release_info: Some("2023-12-31T19:00:00Z".into()),
        last_air_date: Some("2023-12-31T20:00:00Z".into()),
        ..MetaDetails::default()
    };
    let enrichment = TmdbEnrichment {
        release_info: Some("2024-01-01".into()),
        last_air_date: Some("2024-12-31".into()),
        ..empty()
    };

    let result = apply_enrichment(
        base.clone(),
        Some(&enrichment),
        &EpisodeMap::new(),
        &settings(),
        false,
    );

    assert_eq!(result.release_info, base.release_info);
    assert_eq!(result.last_air_date, base.last_air_date);
}

#[test]
fn apply_enrichment_merges_addon_trailers_with_tmdb_trailers() {
    let trailer = |id: &str, key: &str, name: &str, site: &str| MetaTrailer {
        id: id.into(),
        key: key.into(),
        name: name.into(),
        site: site.into(),
        kind: "Trailer".into(),
        ..MetaTrailer::default()
    };
    let addon_youtube = trailer("yt", "aaaaaaaaaaa", "Addon", "YouTube");
    let addon_direct = MetaTrailer {
        url: Some("https://cdn.example/trailer.mp4".into()),
        ..trailer(
            "https://cdn.example/trailer.mp4",
            "https://cdn.example/trailer.mp4",
            "Direct",
            "Direct",
        )
    };
    let tmdb_trailer = MetaTrailer {
        from_tmdb: true,
        ..trailer("tmdb", "bbbbbbbbbbb", "TMDB", "YouTube")
    };
    let tmdb_duplicate = MetaTrailer {
        from_tmdb: true,
        ..trailer("tmdb-dup", "aaaaaaaaaaa", "TMDB copy", "YouTube")
    };
    let base = MetaDetails {
        id: "tt1234567".into(),
        kind: "movie".into(),
        name: "Movie".into(),
        trailers: vec![addon_youtube, addon_direct],
        ..MetaDetails::default()
    };
    let enrichment = TmdbEnrichment {
        trailers: vec![tmdb_trailer, tmdb_duplicate],
        ..empty()
    };

    let result = apply_enrichment(base, Some(&enrichment), &EpisodeMap::new(), &settings(), false);

    assert_eq!(
        result.trailers.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        ["tmdb", "tmdb-dup", "https://cdn.example/trailer.mp4"]
    );
}

#[test]
fn apply_enrichment_preserves_disabled_groups() {
    let base = MetaDetails {
        id: "tt7654321".into(),
        kind: "movie".into(),
        name: "Original".into(),
        description: Some("Original description".into()),
        videos: vec![MetaVideo {
            id: "movie".into(),
            title: "Original title".into(),
            ..MetaVideo::default()
        }],
        ..MetaDetails::default()
    };
    let enrichment = TmdbEnrichment {
        localized_title: Some("Localized".into()),
        description: Some("TMDB description".into()),
        genres: vec!["Sci-Fi".into()],
        backdrop: Some("backdrop".into()),
        logo: Some("logo".into()),
        poster: Some("poster".into()),
        people: vec![MetaPerson {
            name: "Cast Member".into(),
            ..MetaPerson::default()
        }],
        director: vec!["Director".into()],
        writer: vec!["Writer".into()],
        release_info: Some("2025-05-05".into()),
        rating: Some(7.2),
        runtime_minutes: Some(124),
        age_rating: Some("PG-13".into()),
        status: Some("Released".into()),
        countries: vec!["US".into()],
        language: Some("en".into()),
        production_companies: vec![MetaCompany {
            name: "Studio".into(),
            ..MetaCompany::default()
        }],
        ..empty()
    };
    let disabled = TmdbSettings {
        enabled: true,
        use_artwork: false,
        use_basic_info: false,
        use_details: false,
        use_credits: false,
        use_productions: false,
        use_networks: false,
        use_episodes: false,
        ..TmdbSettings::default()
    };

    let result = apply_enrichment(
        base.clone(),
        Some(&enrichment),
        &EpisodeMap::new(),
        &disabled,
        false,
    );

    assert_eq!(result.name, base.name);
    assert_eq!(result.description, base.description);
    assert_eq!(result.genres, base.genres);
    assert_eq!(result.director, base.director);
    assert_eq!(result.cast, base.cast);
    assert_eq!(result.production_companies, base.production_companies);
}

#[test]
fn more_like_this_follows_the_preferred_source() {
    let item = MetaPreview {
        id: "tmdb:1".into(),
        name: "Other".into(),
        ..MetaPreview::default()
    };
    let addon_item = MetaPreview {
        id: "tt9".into(),
        name: "Addon".into(),
        ..MetaPreview::default()
    };
    let base = MetaDetails {
        more_like_this: vec![addon_item.clone()],
        ..MetaDetails::default()
    };
    let enrichment = TmdbEnrichment {
        more_like_this: vec![item.clone()],
        ..empty()
    };
    let kept = apply_enrichment(
        base.clone(),
        Some(&enrichment),
        &EpisodeMap::new(),
        &settings(),
        false,
    );
    assert_eq!(kept.more_like_this, [addon_item]);
    assert_eq!(kept.more_like_this_source, None);
    let replaced = apply_enrichment(base, Some(&enrichment), &EpisodeMap::new(), &settings(), true);
    assert_eq!(replaced.more_like_this, [item]);
    assert_eq!(replaced.more_like_this_source, Some(MoreLikeThisSource::Tmdb));
}

#[test]
fn ratings_round_like_kotlin() {
    assert_eq!(format_rating(0.0), "0.0");
    assert_eq!(format_rating(8.0), "8.0");
    assert_eq!(format_rating(8.25), "8.2");
    assert_eq!(format_rating(6.789), "6.8");
    assert_eq!(format_rating(10.0), "10.0");
}

#[test]
fn tmdb_ids_are_parsed_from_meta_ids() {
    assert_eq!(tmdb_numeric_id("tmdb:603"), Some(603));
    assert_eq!(tmdb_numeric_id("TMDB:1399:1:2"), Some(1399));
    assert_eq!(tmdb_numeric_id("tmdb:x"), None);
    assert_eq!(tmdb_numeric_id("tt0133093"), None);
}

#[test]
fn contains_cjk_or_hangul_detects_japanese_chinese_and_korean_scripts() {
    assert!(contains_cjk_or_hangul("田中敦子"));
    assert!(contains_cjk_or_hangul("成龙"));
    assert!(contains_cjk_or_hangul("김수현"));
    assert!(!contains_cjk_or_hangul("Atsuko Tanaka"));
    assert!(!contains_cjk_or_hangul("Scarlett Johansson"));
}

fn resolve(
    name: Option<&str>,
    original: Option<&str>,
    fallback: Option<&str>,
    language: &str,
) -> Option<String> {
    resolve_person_name(name, original, fallback, language)
}

#[test]
fn resolve_person_name_falls_back_cjk_and_hangul_names_for_other_locales() {
    assert_eq!(
        resolve(Some("田中敦子"), Some("Atsuko Tanaka"), None, "tr-TR").as_deref(),
        Some("Atsuko Tanaka")
    );
    assert_eq!(
        resolve(Some("田中敦子"), Some("田中敦子"), Some("Atsuko Tanaka"), "de-DE").as_deref(),
        Some("Atsuko Tanaka")
    );
    assert_eq!(
        resolve(Some("김수현"), Some("Kim Soo-hyun"), None, "de-DE").as_deref(),
        Some("Kim Soo-hyun")
    );
    assert_eq!(
        resolve(Some("김수현"), Some("김수현"), Some("Kim Soo-hyun"), "fr-FR").as_deref(),
        Some("Kim Soo-hyun")
    );
    assert_eq!(
        resolve(Some("成龙"), Some("Jackie Chan"), None, "es-ES").as_deref(),
        Some("Jackie Chan")
    );
    assert_eq!(
        resolve(Some("成龙"), Some("成龙"), Some("Jackie Chan"), "en-US").as_deref(),
        Some("Jackie Chan")
    );
}

#[test]
fn resolve_person_name_keeps_native_scripts_for_matching_locales() {
    assert_eq!(
        resolve(
            Some("田中敦子"),
            Some("Atsuko Tanaka"),
            Some("Atsuko Tanaka"),
            "ja-JP"
        )
        .as_deref(),
        Some("田中敦子")
    );
    assert_eq!(
        resolve(
            Some("김수현"),
            Some("Kim Soo-hyun"),
            Some("Kim Soo-hyun"),
            "ko-KR"
        )
        .as_deref(),
        Some("김수현")
    );
    assert_eq!(
        resolve(Some("成龙"), Some("Jackie Chan"), Some("Jackie Chan"), "zh-CN").as_deref(),
        Some("成龙")
    );
}

#[test]
fn resolve_person_name_leaves_latin_names_and_handles_blanks() {
    assert_eq!(
        resolve(
            Some("Scarlett Johansson"),
            Some("Scarlett Johansson"),
            None,
            "tr-TR"
        )
        .as_deref(),
        Some("Scarlett Johansson")
    );
    assert_eq!(
        resolve(Some("Tom Hanks"), Some("Tom Hanks"), None, "ja-JP").as_deref(),
        Some("Tom Hanks")
    );
    assert_eq!(
        resolve(None, Some("Takuya Kimura"), None, "tr-TR").as_deref(),
        Some("Takuya Kimura")
    );
    assert_eq!(
        resolve(Some("Scarlett Johansson"), None, None, "tr-TR").as_deref(),
        Some("Scarlett Johansson")
    );
    assert_eq!(resolve(None, None, None, "tr-TR"), None);
    assert_eq!(
        resolve(Some("  木村拓哉  "), Some("Takuya Kimura"), None, "fr-FR").as_deref(),
        Some("Takuya Kimura")
    );
}

#[test]
fn resolve_person_name_handles_cjk_filmography_titles() {
    let title = "攻殻機動隊 STAND ALONE COMPLEX";
    let english = "Ghost in the Shell: Stand Alone Complex";
    assert_eq!(
        resolve(Some(title), Some(title), Some(english), "pl-PL").as_deref(),
        Some(english)
    );
    assert_eq!(
        resolve(Some("Make My Day"), Some("Make My Day"), None, "pl-PL").as_deref(),
        Some("Make My Day")
    );
    assert_eq!(
        resolve(Some(title), Some(title), Some(english), "ja-JP").as_deref(),
        Some(title)
    );
}

/// Serves canned JSON by full target, else by path, on 127.0.0.1 and records each request target.
fn serve(routes: HashMap<&'static str, &'static str>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/3/", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = [0u8; 8192];
            let read = stream.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
            let target = request
                .lines()
                .next()
                .and_then(|line| line.split(' ').nth(1))
                .unwrap_or_default()
                .to_owned();
            let path = target.split('?').next().unwrap_or_default().to_owned();
            seen.lock().unwrap().push(target.clone());
            let (status, body) = match routes.get(target.as_str()).or_else(|| routes.get(path.as_str())) {
                Some(body) => (200, *body),
                None => (404, r#"{"status_code":34}"#),
            };
            let response = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (base, requests)
}

fn service(base: &str) -> TmdbMetadataService {
    TmdbMetadataService::new(TmdbService::with_base(
        HttpClient::new(NetConfig::default()).unwrap(),
        base,
    ))
}

const MOVIE_DETAILS: &str = r#"{
    "title": "Matriz", "original_title": "The Matrix", "overview": " Neo. ",
    "release_date": "1999-03-31", "vote_average": 8.25, "runtime": 136,
    "genres": [{"name": "Ação"}, {"name": " "}],
    "production_countries": [{"iso_3166_1": "US"}, {"iso_3166_1": "AU"}],
    "original_language": "en", "poster_path": "/p.jpg", "backdrop_path": "/b.jpg",
    "production_companies": [{"id": 79, "name": "Village Roadshow", "logo_path": "/v.png"}, {"name": " "}],
    "belongs_to_collection": {"id": 2344, "name": "Matrix: Coleção"}
}"#;
const MOVIE_CREDITS: &str = r#"{
    "cast": [
        {"id": 6384, "name": "Keanu Reeves", "character": "Neo", "profile_path": "/k.jpg"},
        {"id": 7, "name": "田中敦子", "character": "Voice"}
    ],
    "crew": [
        {"id": 9339, "name": "Lana Wachowski", "job": "Director"},
        {"id": 9339, "name": "Lana Wachowski", "job": "Screenplay"}
    ]
}"#;
const MOVIE_CREDITS_EN: &str = r#"{"cast": [{"id": 7, "name": "Atsuko Tanaka"}], "crew": []}"#;
const MOVIE_IMAGES: &str = r#"{"logos": [
    {"file_path": "/en.png", "iso_639_1": "en"},
    {"file_path": "/pt.png", "iso_639_1": "pt", "iso_3166_1": "PT"}
]}"#;
const MOVIE_RELEASE_DATES: &str = r#"{"results": [
    {"iso_3166_1": "US", "release_dates": [{"certification": "R"}]},
    {"iso_3166_1": "PT", "release_dates": [{"certification": " "}, {"certification": "M/16"}]}
]}"#;
const MOVIE_RECOMMENDATIONS: &str = r#"{"results": [
    {"id": 604, "title": "Matrix Reloaded", "backdrop_path": "/r.jpg", "release_date": "2003-05-15", "vote_average": 7.0},
    {"id": 0, "title": "Skipped"},
    {"id": 605, "media_type": "tv", "original_name": "Animatrix"}
]}"#;
const MOVIE_VIDEOS: &str = r#"{"results": [
    {"id": "a", "key": "teaser", "name": "Teaser", "site": "YouTube", "type": "Teaser"},
    {"id": "b", "key": "old", "name": "Old", "site": "YouTube", "type": "Trailer", "iso_639_1": "en", "published_at": "2001"},
    {"id": "c", "key": "local", "name": "Local", "site": "YouTube", "type": "Trailer", "iso_639_1": "pt"},
    {"id": "d", "key": "vimeo", "name": "Vimeo", "site": "Vimeo", "type": "Trailer"},
    {"id": "e", "key": "old", "name": "Duplicate", "site": "youtube", "type": "Clip"}
]}"#;
const COLLECTION: &str = r#"{"name": "Matrix", "parts": [
    {"id": 605, "title": "Revolutions", "release_date": "2003-11-05"},
    {"id": 999, "title": "Untitled future"},
    {"id": 603, "title": "Matriz", "release_date": "1999-03-31", "backdrop_path": "/b.jpg"}
]}"#;

#[tokio::test]
async fn enrich_meta_builds_and_caches_movie_enrichment() {
    let (base, requests) = serve(HashMap::from([
        ("/3/find/tt0133093", r#"{"movie_results":[{"id":603}]}"#),
        ("/3/movie/603", MOVIE_DETAILS),
        ("/3/movie/603/credits", MOVIE_CREDITS),
        ("/3/movie/603/credits?api_key=k&language=en-US", MOVIE_CREDITS_EN),
        ("/3/movie/603/images", MOVIE_IMAGES),
        ("/3/movie/603/release_dates", MOVIE_RELEASE_DATES),
        ("/3/movie/603/recommendations", MOVIE_RECOMMENDATIONS),
        ("/3/movie/603/videos", MOVIE_VIDEOS),
        ("/3/collection/2344", COLLECTION),
    ]));
    let service = service(&base);
    let settings = TmdbSettings {
        language: "pt-PT".into(),
        ..settings()
    };
    let meta = MetaDetails {
        id: "tt0133093".into(),
        kind: "movie".into(),
        name: "The Matrix".into(),
        imdb_rating: Some("8.7".into()),
        release_info: Some("1999".into()),
        ..MetaDetails::default()
    };

    let result = service
        .enrich_meta(meta.clone(), "tt0133093", &settings, "k", false)
        .await;

    // Credits in Portuguese with a CJK name trigger the English credits fallback.
    let english_requests: Vec<String> = requests
        .lock()
        .unwrap()
        .iter()
        .filter(|target| target.contains("language=en-US"))
        .cloned()
        .collect();
    assert_eq!(
        english_requests,
        ["/3/movie/603/credits?api_key=k&language=en-US"]
    );

    assert_eq!(result.name, "Matriz");
    assert_eq!(result.description.as_deref(), Some("Neo."));
    assert_eq!(result.genres, ["Ação"]);
    assert_eq!(result.imdb_rating.as_deref(), Some("8.7"));
    assert_eq!(result.release_info.as_deref(), Some("1999"));
    assert_eq!(
        result.background.as_deref(),
        Some("https://image.tmdb.org/t/p/w1280/b.jpg")
    );
    assert_eq!(
        result.poster.as_deref(),
        Some("https://image.tmdb.org/t/p/w500/p.jpg")
    );
    assert_eq!(
        result.logo.as_deref(),
        Some("https://image.tmdb.org/t/p/w500/pt.png")
    );
    assert_eq!(result.age_rating.as_deref(), Some("M/16"));
    assert_eq!(result.runtime.as_deref(), Some("136m"));
    assert_eq!(result.country.as_deref(), Some("US, AU"));
    assert_eq!(result.language.as_deref(), Some("en"));
    assert_eq!(result.director, ["Lana Wachowski"]);
    assert!(result.writer.is_empty());
    let cast: Vec<(&str, Option<&str>)> = result
        .cast
        .iter()
        .map(|person| (person.name.as_str(), person.role.as_deref()))
        .collect();
    assert_eq!(
        cast,
        [
            ("Lana Wachowski", Some("Director")),
            ("Keanu Reeves", Some("Neo")),
            ("Atsuko Tanaka", Some("Voice")),
        ]
    );
    assert_eq!(
        result.cast[1].photo.as_deref(),
        Some("https://image.tmdb.org/t/p/w500/k.jpg")
    );
    assert_eq!(result.cast[1].tmdb_id, Some(6384));
    assert_eq!(
        result.production_companies,
        [MetaCompany {
            name: "Village Roadshow".into(),
            logo: Some("https://image.tmdb.org/t/p/w300/v.png".into()),
            tmdb_id: Some(79),
        }]
    );

    let recommendations: Vec<(&str, &str, &str)> = result
        .more_like_this
        .iter()
        .map(|item| (item.id.as_str(), item.kind.as_str(), item.name.as_str()))
        .collect();
    assert_eq!(
        recommendations,
        [
            ("tmdb:604", "movie", "Matrix Reloaded"),
            ("tmdb:605", "series", "Animatrix")
        ]
    );
    assert_eq!(
        result.more_like_this[0].poster.as_deref(),
        Some("https://image.tmdb.org/t/p/w780/r.jpg")
    );
    assert_eq!(result.more_like_this[0].release_info.as_deref(), Some("2003"));
    assert_eq!(result.more_like_this[0].imdb_rating.as_deref(), Some("7.0"));
    assert_eq!(result.more_like_this_source, Some(MoreLikeThisSource::Tmdb));

    assert_eq!(result.collection_name.as_deref(), Some("Matrix: Coleção"));
    let parts: Vec<&str> = result
        .collection_items
        .iter()
        .map(|item| item.id.as_str())
        .collect();
    assert_eq!(parts, ["tmdb:603", "tmdb:605", "tmdb:999"]);
    assert_eq!(result.collection_items[0].poster_shape, PosterShape::Landscape);

    let trailers: Vec<(&str, &str)> = result
        .trailers
        .iter()
        .map(|trailer| (trailer.key.as_str(), trailer.kind.as_str()))
        .collect();
    assert_eq!(
        trailers,
        [("local", "Trailer"), ("old", "Trailer"), ("teaser", "Teaser")]
    );
    assert!(result.trailers.iter().all(|trailer| trailer.from_tmdb));
    assert_eq!(result.trailers[0].iso_639_1.as_deref(), Some("pt"));

    // Everything is cached: a second enrichment makes no request.
    let count = requests.lock().unwrap().len();
    let again = service
        .enrich_meta(meta, "tt0133093", &settings, "k", false)
        .await;
    assert_eq!(again, result);
    assert_eq!(requests.lock().unwrap().len(), count);
}

const TV_DETAILS: &str = r#"{
    "name": "Show", "first_air_date": "2020-01-01", "last_air_date": "2022-05-05",
    "episode_run_time": [42], "origin_country": ["GB"], "number_of_seasons": 1,
    "created_by": [{"id": 1, "name": "Creator One", "profile_path": "/c.jpg"}],
    "networks": [{"id": 4, "name": "BBC One"}]
}"#;
const TV_CREDITS: &str = r#"{
    "cast": [{"id": 2, "name": "Lead", "roles": [{"character": "Hero"}, {"character": "Twin"}]}],
    "crew": [{"id": 3, "name": "Writer", "jobs": [{"job": "Writer"}, {"job": "Story"}]}]
}"#;
const TV_SEASON: &str = r#"{"poster_path": "/s1.jpg", "episodes": [
    {"episode_number": 1, "name": "Pilot", "overview": "First", "still_path": "/e1.jpg", "runtime": 50, "air_date": "2020-01-01"},
    {"name": "No number"}
]}"#;
const TV_SEASON_VIDEOS: &str = r#"{"results": [{"id": "s", "key": "season1", "name": "Season trailer", "site": "YouTube", "type": "Trailer", "official": true}]}"#;
const TV_RATINGS: &str = r#"{"results": [{"iso_3166_1": "US", "rating": "TV-14"}]}"#;

#[tokio::test]
async fn enrich_meta_maps_series_credits_episodes_and_season_trailers() {
    let (base, _requests) = serve(HashMap::from([
        ("/3/tv/1399", TV_DETAILS),
        ("/3/tv/1399/aggregate_credits", TV_CREDITS),
        ("/3/tv/1399/content_ratings", TV_RATINGS),
        ("/3/tv/1399/videos", r#"{"results": []}"#),
        ("/3/tv/1399/season/1/videos", TV_SEASON_VIDEOS),
        ("/3/tv/1399/season/1", TV_SEASON),
    ]));
    let service = service(&base);
    let meta = MetaDetails {
        id: "tmdb:1399".into(),
        kind: "series".into(),
        name: "Addon Show".into(),
        videos: vec![
            MetaVideo {
                id: "e1".into(),
                title: "Episode 1".into(),
                season: Some(1),
                episode: Some(1),
                thumbnail: Some("addon.jpg".into()),
                ..MetaVideo::default()
            },
            MetaVideo {
                id: "e2".into(),
                title: "Episode 2".into(),
                season: Some(1),
                episode: Some(2),
                ..MetaVideo::default()
            },
        ],
        ..MetaDetails::default()
    };

    let result = service
        .enrich_meta(meta, "tmdb:1399", &settings(), "k", false)
        .await;

    assert_eq!(result.name, "Show");
    assert_eq!(result.runtime.as_deref(), Some("42m"));
    assert_eq!(result.country.as_deref(), Some("GB"));
    assert_eq!(result.age_rating.as_deref(), Some("TV-14"));
    assert_eq!(result.director, ["Creator One"]);
    assert!(result.writer.is_empty());
    assert_eq!(result.networks[0].name, "BBC One");
    let cast: Vec<(&str, Option<&str>)> = result
        .cast
        .iter()
        .map(|person| (person.name.as_str(), person.role.as_deref()))
        .collect();
    assert_eq!(cast, [("Creator One", Some("Creator")), ("Lead", Some("Hero"))]);
    assert_eq!(result.videos[0].title, "Pilot");
    assert_eq!(
        result.videos[0].thumbnail.as_deref(),
        Some("https://image.tmdb.org/t/p/w500/e1.jpg")
    );
    assert_eq!(
        result.videos[0].season_poster.as_deref(),
        Some("https://image.tmdb.org/t/p/w500/s1.jpg")
    );
    assert_eq!(result.videos[0].runtime, Some(50));
    assert_eq!(result.videos[1].title, "Episode 2");
    assert_eq!(result.trailers.len(), 1);
    assert_eq!(result.trailers[0].season_number, Some(1));
    assert_eq!(
        result.trailers[0].display_name.as_deref(),
        Some("\u{2}trailer_season_label\u{1f}1\u{1f}Season trailer\u{3}")
    );
}

#[tokio::test]
async fn disabled_settings_or_missing_key_leave_meta_untouched() {
    let service = service("http://127.0.0.1:9/3/");
    let meta = MetaDetails {
        id: "tmdb:1".into(),
        kind: "movie".into(),
        name: "Movie".into(),
        ..MetaDetails::default()
    };
    let disabled = TmdbSettings::default();
    assert_eq!(
        service
            .enrich_meta(meta.clone(), "tmdb:1", &disabled, "k", false)
            .await,
        meta
    );
    assert_eq!(
        service
            .enrich_meta(meta.clone(), "tmdb:1", &settings(), " ", false)
            .await,
        meta
    );
    assert_eq!(
        service
            .fetch_standalone_meta("movie", "tt1", &settings(), "k")
            .await,
        None
    );
}

#[tokio::test]
async fn standalone_meta_comes_from_tmdb_alone() {
    let (base, _requests) = serve(HashMap::from([("/3/movie/603", MOVIE_DETAILS)]));
    let service = service(&base);
    let settings = TmdbSettings {
        use_trailers: false,
        use_more_like_this: false,
        use_collections: false,
        ..settings()
    };
    let meta = service
        .fetch_standalone_meta("movie", "tmdb:603", &settings, "k")
        .await
        .unwrap();
    assert_eq!(meta.id, "tmdb:603");
    assert_eq!(meta.name, "Matriz");
    assert_eq!(meta.release_info.as_deref(), Some("1999-03-31"));
    assert_eq!(meta.imdb_rating.as_deref(), Some("8.2"));
    assert_eq!(meta.collection_name.as_deref(), Some("Matrix: Coleção"));
    assert!(meta.collection_items.is_empty());
}

#[tokio::test]
async fn localized_backdrop_prefers_the_language_and_is_cached() {
    let (base, requests) = serve(HashMap::from([
        ("/3/find/tt0133093", r#"{"movie_results":[{"id":603}]}"#),
        (
            "/3/movie/603/images",
            r#"{"backdrops": [
                {"file_path": "/en.jpg", "iso_639_1": "en"},
                {"file_path": "/pt.jpg", "iso_639_1": "pt", "iso_3166_1": "PT"}
            ]}"#,
        ),
    ]));
    let service = service(&base);
    let first = service
        .fetch_localized_backdrop("k", "tt0133093", "movie", "pt-PT")
        .await;
    assert_eq!(first.as_deref(), Some("https://image.tmdb.org/t/p/w1280/pt.jpg"));
    let again = service
        .fetch_localized_backdrop("k", "tt0133093", "movie", "pt-PT")
        .await;
    assert_eq!(again, first);
    let image_requests = requests
        .lock()
        .unwrap()
        .iter()
        .filter(|target| target.contains("/images"))
        .count();
    assert_eq!(image_requests, 1);
    assert_eq!(
        service
            .fetch_localized_backdrop("k", "tt0133093", "channel", "pt-PT")
            .await,
        None
    );
}

#[tokio::test]
async fn person_detail_maps_credits_and_falls_back_to_english_biography() {
    let (base, requests) = serve(HashMap::from([
        (
            "/3/person/31",
            r#"{"id": 31, "name": "Pessoa", "biography": " ", "birthday": "1956-07-09",
                "place_of_birth": "Concord", "profile_path": "/p31.jpg", "known_for_department": "Acting"}"#,
        ),
        (
            "/3/person/31?api_key=k&language=en",
            r#"{"id": 31, "name": "Person", "biography": "English biography."}"#,
        ),
        (
            "/3/person/31/combined_credits",
            r#"{"cast": [
                {"id": 1, "media_type": "movie", "title": "Low", "poster_path": "/1.jpg", "vote_average": 5.0, "release_date": "1994-07-06", "popularity": 3.5},
                {"id": 2, "media_type": "movie", "title": "High", "backdrop_path": "/2.jpg", "vote_average": 8.0},
                {"id": 1, "media_type": "movie", "title": "Duplicate", "poster_path": "/1b.jpg", "vote_average": 9.0},
                {"id": 3, "media_type": "movie", "title": "No art"},
                {"id": 4, "media_type": "tv", "name": "Show", "poster_path": "/4.jpg", "first_air_date": "2001-01-01"},
                {"id": 5, "media_type": "tv", "name": "Talk", "poster_path": "/5.jpg", "genre_ids": [10767], "character": "Self - Guest"}
            ], "crew": [
                {"id": 6, "media_type": "movie", "title": "Directed", "poster_path": "/6.jpg", "job": "Director"}
            ]}"#,
        ),
    ]));
    let service = service(&base);
    let settings = TmdbSettings {
        language: "pt-PT".into(),
        ..settings()
    };
    let person = service
        .fetch_person_detail(&settings, "k", 31, None)
        .await
        .unwrap();
    assert_eq!(person.tmdb_id, 31);
    assert_eq!(person.name, "Pessoa");
    assert_eq!(person.biography.as_deref(), Some("English biography."));
    assert_eq!(person.birthday.as_deref(), Some("1956-07-09"));
    assert_eq!(person.known_for.as_deref(), Some("Acting"));
    assert_eq!(
        person.profile_photo.as_deref(),
        Some("https://image.tmdb.org/t/p/w500/p31.jpg")
    );
    let movies: Vec<(&str, &str)> = person
        .movie_credits
        .iter()
        .map(|item| (item.id.as_str(), item.name.as_str()))
        .collect();
    assert_eq!(movies, vec![("tmdb:1", "Duplicate"), ("tmdb:2", "High")]);
    assert_eq!(
        person.movie_credits[1].poster.as_deref(),
        Some("https://image.tmdb.org/t/p/w780/2.jpg")
    );
    assert_eq!(person.tv_credits.len(), 1);
    assert_eq!(person.tv_credits[0].kind, "series");
    assert_eq!(person.tv_credits[0].release_info.as_deref(), Some("2001"));

    let crew = service
        .fetch_person_detail(&settings, "k", 31, Some(true))
        .await
        .unwrap();
    assert_eq!(crew.movie_credits[0].name, "Directed");
    let person_requests = requests
        .lock()
        .unwrap()
        .iter()
        .filter(|target| target.starts_with("/3/person/31?"))
        .count();
    assert_eq!(person_requests, 4);
    assert!(
        service
            .fetch_person_detail(&TmdbSettings::default(), "k", 31, None)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn entity_browse_maps_the_header_and_rails_in_source_order() {
    let (base, requests) = serve(HashMap::from([
        (
            "/3/company/7",
            r#"{"id": 7, "name": "Studio", "description": "About the studio.", "headquarters": "Lisbon",
                "logo_path": "/logo7.png", "origin_country": "PT"}"#,
        ),
        (
            "/3/discover/movie",
            r#"{"page": 1, "total_pages": 3, "results": [
                {"id": 1, "title": "東京", "original_title": "東京", "poster_path": "/1.jpg", "release_date": "2020-05-01"},
                {"id": 2, "title": "Filme", "backdrop_path": "/2.jpg", "overview": " "},
                {"id": 0, "title": "Zero", "poster_path": "/0.jpg"},
                {"id": 3, "title": "No art"}
            ]}"#,
        ),
        (
            "/3/discover/movie?api_key=k&language=en&page=1&sort_by=popularity.desc&with_companies=7",
            r#"{"results": [{"id": 1, "title": "Tokyo"}]}"#,
        ),
        (
            "/3/discover/tv",
            r#"{"total_pages": 1, "results": [
                {"id": 4, "name": "Série", "poster_path": "/4.jpg", "backdrop_path": "/b4.jpg", "first_air_date": "2019-02-02"}
            ]}"#,
        ),
        (
            "/3/network/9",
            r#"{"id": 9, "name": " ", "description": "Ignored", "logo_path": null}"#,
        ),
    ]));
    let service = service(&base);
    let settings = TmdbSettings {
        language: "pt-PT".into(),
        ..settings()
    };
    let data = service
        .fetch_entity_browse(
            &settings,
            "k",
            TmdbEntityKind::Company,
            7,
            "Movie",
            Some("Fallback"),
        )
        .await
        .unwrap();
    assert_eq!(data.header.name, "Studio");
    assert_eq!(
        data.header.logo.as_deref(),
        Some("https://image.tmdb.org/t/p/w500/logo7.png")
    );
    assert_eq!(data.header.secondary_label.as_deref(), Some("Lisbon"));
    assert_eq!(data.header.origin_country.as_deref(), Some("PT"));
    assert_eq!(data.header.description.as_deref(), Some("About the studio."));
    let order: Vec<(TmdbEntityMediaType, TmdbEntityRailType)> = data
        .rails
        .iter()
        .map(|rail| (rail.media_type, rail.rail_type))
        .collect();
    assert_eq!(
        order,
        vec![
            (TmdbEntityMediaType::Movie, TmdbEntityRailType::Popular),
            (TmdbEntityMediaType::Movie, TmdbEntityRailType::TopRated),
            (TmdbEntityMediaType::Movie, TmdbEntityRailType::Recent),
            (TmdbEntityMediaType::Tv, TmdbEntityRailType::Popular),
            (TmdbEntityMediaType::Tv, TmdbEntityRailType::TopRated),
            (TmdbEntityMediaType::Tv, TmdbEntityRailType::Recent),
        ]
    );
    let popular = &data.rails[0];
    assert!(popular.has_more);
    let names: Vec<&str> = popular.items.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, vec!["Tokyo", "Filme"]);
    assert_eq!(popular.items[0].id, "tmdb:1");
    assert_eq!(popular.items[0].release_info.as_deref(), Some("2020"));
    assert_eq!(
        popular.items[1].poster.as_deref(),
        Some("https://image.tmdb.org/t/p/w780/2.jpg")
    );
    assert_eq!(popular.items[1].description, None);
    let series = &data.rails[3].items[0];
    assert_eq!(series.kind, "series");
    assert_eq!(
        series.banner.as_deref(),
        Some("https://image.tmdb.org/t/p/w1280/b4.jpg")
    );
    assert!(!data.rails[3].has_more);
    {
        let seen = requests.lock().unwrap();
        assert!(seen.iter().any(|target| target.starts_with("/3/discover/movie?")
            && target.contains("sort_by=vote_average.desc")
            && target.contains("vote_count.gte=200")));
        assert!(
            seen.iter()
                .any(|target| target.contains("sort_by=first_air_date.desc"))
        );
        assert!(
            seen.iter()
                .any(|target| target.contains("sort_by=primary_release_date.desc"))
        );
        assert!(seen.iter().any(|target| target == "/3/company/7?api_key=k"));
    }

    let network = service
        .fetch_entity_browse(
            &settings,
            "k",
            TmdbEntityKind::Network,
            9,
            "movie",
            Some("Channel"),
        )
        .await
        .unwrap();
    assert_eq!(network.header.name, "Channel");
    assert_eq!(network.header.description, None);
    assert_eq!(network.rails.len(), 3);
    assert!(
        network
            .rails
            .iter()
            .all(|rail| rail.media_type == TmdbEntityMediaType::Tv)
    );
    assert!(
        requests
            .lock()
            .unwrap()
            .iter()
            .any(|target| target.contains("with_networks=9"))
    );
    assert!(
        service
            .fetch_entity_browse(
                &TmdbSettings::default(),
                "k",
                TmdbEntityKind::Company,
                7,
                "movie",
                None
            )
            .await
            .is_none()
    );
}
