use super::*;
use serde_json::json;

#[test]
fn trakt_direct_ids_and_search_respect_type_and_priority() {
    assert_eq!(trakt_direct("imdb:tt123:2:3").as_deref(), Some("tt123"));
    assert_eq!(trakt_direct("trakt:456").as_deref(), Some("456"));
    assert_eq!(trakt_direct("tmdb:123"), None);
    let rows = json!([
        {"type":"movie","movie":{"ids":{"imdb":"tt123"}}},
        {"type":"show","show":{"ids":{"trakt":456,"slug":"test","imdb":"tt789"}}}
    ]);
    assert_eq!(trakt_search(&rows, "show").as_deref(), Some("tt789"));
}

#[test]
fn trakt_maps_images_rating_date_and_unique_series() {
    let rows = json!([
        {"title":" ","original_title":"Series","first_aired":"2024-01-02","ids":{"tmdb":12},"rating":7.86,"images":{"poster":["https://example.org/poster"]}},
        {"title":"Duplicate","ids":{"tmdb":12}},
        {"title":"No id"},
        {"title":"Slug","ids":{"slug":"test"}}
    ]);
    let items = trakt_items(&rows, "show");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].stable_key(), "series:tmdb:12");
    assert_eq!(items[0].name, "Series");
    assert_eq!(items[0].poster.as_deref(), Some("https://example.org/poster"));
    assert_eq!(items[0].release_info.as_deref(), Some("2024"));
    assert_eq!(items[0].imdb_rating.as_deref(), Some("7.9"));
    assert_eq!(items[1].id, "series:test");
}

#[test]
fn simkl_search_selects_type_and_restricts_query_keys() {
    assert_eq!(simkl_param("tt123:2:3"), Some(("imdb".into(), "tt123".into())));
    assert_eq!(simkl_param("other:123"), None);
    let rows = json!([{"type":"anime","ids":{"simkl":1}},{"type":"show","ids":{"simkl":2}}]);
    assert_eq!(simkl_target(&rows, "show").as_deref(), Some("/tv/2"));
    assert_eq!(simkl_target(&rows, "movie").as_deref(), Some("/anime/1"));
}

#[test]
fn simkl_prefers_recommendations_and_profile_anime_ids() {
    let detail = json!({"users_recommendations":[
        {"type":"anime","anime_type":"movie","title":"Title","en_title":"English","year":2024,"ids":{"simkl":1,"mal":"2","kitsu":3,"imdb":"tt123"}}
    ],"similar":[
        {"title":"Duplicate","year":2024,"ids":{"simkl":1}},
        {"title":"Missing year","ids":{"simkl":2}},
        {"title":"Other","year":2023,"poster":"/art/","ids":{"simkl":3}}
    ]});
    let items = simkl_items(&detail, SimklAnimeIdPreference::Kitsu);
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].stable_key(), "movie:kitsu:3");
    assert_eq!(items[0].name, "English");
    assert_eq!(items[1].stable_key(), "series:simkl:3");
    assert!(
        items[1]
            .banner
            .as_ref()
            .unwrap()
            .ends_with("/posters/art_w.webp&q=90")
    );
    assert_eq!(simkl_items(&detail, SimklAnimeIdPreference::Imdb)[0].id, "tt123");
}

#[test]
fn simkl_types_are_trimmed_and_lowercased() {
    let rows = json!([{"type":" Movie ","ids":{"simkl":7}}]);
    assert_eq!(simkl_target(&rows, "movie").as_deref(), Some("/movies/7"));
    let detail = json!({"similar":[{
        "type":" Anime ","anime_type":"Movie","title":"Film","year":2024,
        "ids":{"simkl":1,"kitsu":2}
    }]});
    let items = simkl_items(&detail, SimklAnimeIdPreference::Kitsu);
    assert_eq!(items[0].kind, "movie");
    assert_eq!(items[0].id, "kitsu:2");
}

#[test]
fn provider_limits_preserve_order() {
    let rows: Vec<_> = (1..=25)
        .map(|id| json!({"title":"Item","year":2020,"ids":{"simkl":id,"trakt":id}}))
        .collect();
    let trakt = trakt_items(&json!(rows), "movie");
    let simkl = simkl_items(&json!({"similar":rows}), SimklAnimeIdPreference::Mal);
    assert_eq!(trakt.len(), 20);
    assert_eq!(simkl.len(), 20);
    assert_eq!(trakt[19].id, "trakt:20");
    assert_eq!(simkl[19].id, "simkl:20");
}
