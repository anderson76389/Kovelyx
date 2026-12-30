//! Meta details parser, ported from `MetaDetailsParser.kt`.

use nuvio_core::meta::{MetaDetails, MetaLink, MetaPerson, MetaTrailer, MetaVideo, SPECIALS_SEASON_NUMBER};
use nuvio_core::streams::StreamItem;
use serde_json::{Map, Value};

use crate::AddonError;
use crate::json::{array, boolean, int, string, string_list, string_list_or_csv, whole_number};

/// `MetaDetailsParser.parse`: accepts `{meta}`, `{data:{meta}}`, a bare meta object or a bare
/// `data` meta, because addons are lenient about the envelope.
pub fn parse_meta(payload: &str) -> Result<MetaDetails, AddonError> {
    let value: serde_json::Value =
        serde_json::from_str(payload).map_err(|error| AddonError::Json(error.to_string()))?;
    let root = value
        .as_object()
        .ok_or_else(|| AddonError::Meta("Expected a JSON object".into()))?;
    let meta = extract_meta(root)
        .ok_or_else(|| AddonError::Meta("Response did not contain a valid meta object".into()))?;
    let links = links(meta);
    let videos = videos(meta);
    Ok(MetaDetails {
        id: required_string(meta, "id")?,
        kind: required_string(meta, "type")?,
        name: required_string(meta, "name")?,
        imdb_id: string(meta, "imdb_id"),
        poster: string(meta, "poster"),
        background: string(meta, "background").or_else(|| crate::json::text(meta, "landscapePoster")),
        logo: string(meta, "logo"),
        description: string(meta, "description"),
        release_info: string(meta, "releaseInfo"),
        last_air_date: string(meta, "lastAirDate"),
        status: string(meta, "status"),
        imdb_rating: string(meta, "imdbRating"),
        age_rating: age_rating(meta),
        runtime: string(meta, "runtime"),
        genres: string_list(meta, "genres"),
        director: people_names(meta, &links, "director", &["director", "directors"]),
        writer: people_names(meta, &links, "writer", &["writer", "writers", "screenplay"]),
        cast: cast(meta, &links),
        country: string(meta, "country"),
        awards: string(meta, "awards"),
        language: string(meta, "language"),
        website: string(meta, "website"),
        has_scheduled_videos: behavior_hint(meta, "hasScheduledVideos").unwrap_or(false),
        default_video_id: behavior_hint_string(meta, "defaultVideoId"),
        trailers: trailers(meta),
        links,
        season_posters: season_posters(meta, &videos),
        videos,
        ..MetaDetails::default()
    })
}

fn extract_meta(root: &Map<String, Value>) -> Option<&Map<String, Value>> {
    let data = root.get("data").and_then(Value::as_object);
    [
        root.get("meta").and_then(Value::as_object),
        data.and_then(|data| data.get("meta")).and_then(Value::as_object),
        data.filter(|data| looks_like_meta(data)),
        Some(root).filter(|root| looks_like_meta(root)),
    ]
    .into_iter()
    .flatten()
    .next()
}

fn looks_like_meta(object: &Map<String, Value>) -> bool {
    string(object, "id").is_some() && string(object, "type").is_some() && string(object, "name").is_some()
}

fn required_string(object: &Map<String, Value>, name: &str) -> Result<String, AddonError> {
    string(object, name)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| AddonError::Meta(format!("Missing required field '{name}'")))
}

fn behavior_hint(object: &Map<String, Value>, name: &str) -> Option<bool> {
    object
        .get("behaviorHints")
        .and_then(Value::as_object)
        .and_then(|hints| boolean(hints, name))
}

fn behavior_hint_string(object: &Map<String, Value>, name: &str) -> Option<String> {
    object
        .get("behaviorHints")
        .and_then(Value::as_object)
        .and_then(|hints| string(hints, name))
}

fn app_extras(object: &Map<String, Value>) -> Option<&Map<String, Value>> {
    object.get("app_extras").and_then(Value::as_object)
}

fn age_rating(object: &Map<String, Value>) -> Option<String> {
    let extras = app_extras(object);
    [
        string(object, "ageRating"),
        extras.and_then(|extras| string(extras, "certificationLocal")),
        extras.and_then(|extras| string(extras, "certification")),
    ]
    .into_iter()
    .flatten()
    .map(|value| value.trim().to_owned())
    .find(|value| !value.is_empty())
}

fn links(object: &Map<String, Value>) -> Vec<MetaLink> {
    array(object, "links")
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|link| {
            Some(MetaLink {
                name: crate::json::text(link, "name")?,
                category: crate::json::text(link, "category")?,
                url: crate::json::text(link, "url")?,
            })
        })
        .collect()
}

fn people_names(
    object: &Map<String, Value>,
    links: &[MetaLink],
    csv_field: &str,
    categories: &[&str],
) -> Vec<String> {
    let mut names = string_list_or_csv(object, csv_field);
    if let Some(extras) = app_extras(object) {
        names.extend(
            people(extras, &format!("{csv_field}s"))
                .iter()
                .map(|p| p.name.clone()),
        );
    }
    names.extend(
        links
            .iter()
            .filter(|link| categories.iter().any(|c| link.category.eq_ignore_ascii_case(c)))
            .map(|link| link.name.clone()),
    );
    deduplicate(names)
}

fn deduplicate(names: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    names
        .into_iter()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .filter(|name| seen.insert(name.to_ascii_lowercase()))
        .collect()
}

fn people(object: &Map<String, Value>, name: &str) -> Vec<MetaPerson> {
    match object.get(name) {
        Some(Value::Array(_)) => array(object, name)
            .iter()
            .filter_map(|element| match element {
                Value::Object(person) => {
                    let person_name = crate::json::text(person, "name")?;
                    Some(MetaPerson {
                        name: person_name,
                        role: crate::json::text(person, "character"),
                        photo: crate::json::text(person, "photo"),
                        tmdb_id: int(person, "tmdbId").filter(|id| *id > 0).map(i64::from),
                    })
                }
                other => match string(&Map::from_iter([("v".to_string(), other.clone())]), "v") {
                    Some(name) if !name.trim().is_empty() => Some(MetaPerson {
                        name: name.trim().to_owned(),
                        ..MetaPerson::default()
                    }),
                    _ => None,
                },
            })
            .collect(),
        Some(_) => string(object, name)
            .map(|value| {
                value
                    .split(',')
                    .map(|name| MetaPerson {
                        name: name.trim().to_owned(),
                        ..MetaPerson::default()
                    })
                    .collect()
            })
            .unwrap_or_default(),
        None => Vec::new(),
    }
}

fn cast(object: &Map<String, Value>, links: &[MetaLink]) -> Vec<MetaPerson> {
    let mut merged: std::collections::HashMap<String, MetaPerson> = std::collections::HashMap::new();
    let mut order = Vec::new();
    let from_extras = app_extras(object)
        .map(|extras| people(extras, "cast"))
        .unwrap_or_default();
    let from_top_level: Vec<MetaPerson> = string_list_or_csv(object, "cast")
        .into_iter()
        .map(|name| MetaPerson {
            name,
            ..MetaPerson::default()
        })
        .collect();
    let from_links: Vec<MetaPerson> = links
        .iter()
        .filter(|link| {
            ["cast", "actor", "actors"]
                .iter()
                .any(|category| link.category.eq_ignore_ascii_case(category))
        })
        .map(|link| MetaPerson {
            name: link.name.clone(),
            ..MetaPerson::default()
        })
        .collect();
    for person in from_extras.into_iter().chain(from_top_level).chain(from_links) {
        let name = person.name.trim().to_owned();
        if name.is_empty() {
            continue;
        }
        let key = name.to_ascii_lowercase();
        match merged.get_mut(&key) {
            Some(existing) => {
                existing.role = existing.role.take().or(person.role);
                existing.photo = existing.photo.take().or(person.photo);
                existing.tmdb_id = existing.tmdb_id.or(person.tmdb_id);
            }
            None => {
                order.push(key.clone());
                merged.insert(key, MetaPerson { name, ..person });
            }
        }
    }
    order.into_iter().filter_map(|key| merged.remove(&key)).collect()
}

const IMDB_ID: &str = "tt";

fn videos(object: &Map<String, Value>) -> Vec<MetaVideo> {
    array(object, "videos")
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|video| {
            let id = string(video, "id")?;
            let title = string(video, "title").or_else(|| string(video, "name"))?;
            Some(MetaVideo {
                id,
                title,
                released: string(video, "released"),
                available: boolean(video, "available").unwrap_or(true),
                thumbnail: string(video, "thumbnail"),
                season_poster: string(video, "seasonPoster").or_else(|| string(video, "season_poster_path")),
                season: int(video, "season"),
                episode: int(video, "episode"),
                overview: string(video, "overview").or_else(|| string(video, "description")),
                runtime: nuvio_core::meta::parse_runtime_minutes(string(video, "runtime").as_deref()),
                rating: string(video, "rating")
                    .and_then(|rating| rating.trim().parse::<f64>().ok())
                    .filter(|rating| *rating > 0.0),
                streams: embedded_streams(video),
                imdb_id: string(video, "imdb_id")
                    .map(|id| id.trim().to_owned())
                    .filter(|id| is_imdb_id(id)),
                imdb_season: whole_number(video, "imdbSeason"),
                imdb_episode: whole_number(video, "imdbEpisode"),
            })
        })
        .collect()
}

fn is_imdb_id(candidate: &str) -> bool {
    candidate
        .strip_prefix(IMDB_ID)
        .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
}

fn embedded_streams(video: &Map<String, Value>) -> Vec<StreamItem> {
    array(video, "streams")
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|stream| {
            let stream_data = stream.get("streamData").and_then(Value::as_object);
            let addon_name = stream_data
                .and_then(|data| string(data, "addon"))
                .or_else(|| string(stream, "name"))
                .unwrap_or_else(|| "Embedded".to_string());
            let addon_id = stream_data
                .and_then(|data| string(data, "id"))
                .unwrap_or_default();
            crate::streams::parse_stream(stream, &addon_name, &addon_id, None)
        })
        .collect()
}

fn season_posters(object: &Map<String, Value>, videos: &[MetaVideo]) -> Vec<(i32, String)> {
    let Some(extras) = app_extras(object) else {
        return Vec::new();
    };
    let keyed = keyed_season_posters(extras.get("seasonPosters"))
        .or_else(|| keyed_season_posters(extras.get("seasonPosterByNumber")))
        .filter(|posters| !posters.is_empty());
    if let Some(posters) = keyed {
        return posters;
    }
    let Some(posters) = extras.get("seasonPosters").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seasons: Vec<i32> = videos
        .iter()
        .filter_map(|video| video.season)
        .filter(|season| *season >= SPECIALS_SEASON_NUMBER)
        .collect();
    seasons.sort_unstable();
    seasons.dedup();
    let positive: Vec<i32> = seasons
        .iter()
        .copied()
        .filter(|season| *season > SPECIALS_SEASON_NUMBER)
        .collect();
    let mapped: Vec<i32> = if seasons.len() == posters.len() {
        seasons
    } else if positive.len() == posters.len() {
        positive
    } else if !positive.is_empty()
        && posters.len() == positive.len() + 1
        && matches!(posters.first(), Some(Value::Null))
    {
        std::iter::once(SPECIALS_SEASON_NUMBER).chain(positive).collect()
    } else {
        (1..=posters.len() as i32).collect()
    };
    posters
        .iter()
        .enumerate()
        .filter_map(|(index, poster)| {
            let poster = poster.as_str()?.trim();
            if poster.is_empty() {
                return None;
            }
            mapped.get(index).map(|season| (*season, poster.to_string()))
        })
        .collect()
}

fn keyed_season_posters(value: Option<&Value>) -> Option<Vec<(i32, String)>> {
    let posters = value?.as_object()?;
    let mut keyed: Vec<(i32, String)> = posters
        .iter()
        .filter_map(|(season, poster)| {
            let season = season.parse::<i32>().ok()?;
            let poster = poster.as_str()?.trim();
            (!poster.is_empty()).then(|| (season, poster.to_string()))
        })
        .collect();
    keyed.sort_by_key(|(season, _)| *season);
    Some(keyed)
}

fn trailers(object: &Map<String, Value>) -> Vec<MetaTrailer> {
    let names: std::collections::HashMap<String, String> = array(object, "trailerStreams")
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|stream| {
            let key = crate::json::text(stream, "ytId")?;
            let name = ["title", "name", "description"]
                .iter()
                .find_map(|field| crate::json::text(stream, field))?;
            Some((key, name))
        })
        .collect();
    let mut from_legacy = legacy_trailers(object, &names);
    let mut known_youtube: std::collections::HashSet<String> = from_legacy
        .iter()
        .filter(|trailer| trailer.url.is_none())
        .map(|trailer| trailer.key.clone())
        .collect();
    let mut known_urls: std::collections::HashSet<String> = from_legacy
        .iter()
        .filter_map(|trailer| trailer.url.clone())
        .collect();
    let mut from_streams = Vec::new();
    for stream in array(object, "trailerStreams")
        .iter()
        .filter_map(Value::as_object)
    {
        let name = ["title", "name", "description"]
            .iter()
            .find_map(|field| crate::json::text(stream, field));
        let thumbnail = crate::json::text(stream, "thumbnail");
        if let Some(key) = crate::json::text(stream, "ytId") {
            if !known_youtube.insert(key.clone()) {
                continue;
            }
            from_streams.push(MetaTrailer {
                id: key.clone(),
                key,
                name: name.unwrap_or_else(|| "Trailer".to_string()),
                site: "YouTube".to_string(),
                thumbnail,
                ..MetaTrailer::default()
            });
            continue;
        }
        let Some(url) = crate::json::text(stream, "url").filter(|url| is_http(url)) else {
            continue;
        };
        if !known_urls.insert(url.clone()) {
            continue;
        }
        from_streams.push(MetaTrailer {
            id: url.clone(),
            key: url.clone(),
            name: name.unwrap_or_else(|| "Trailer".to_string()),
            site: "Direct".to_string(),
            url: Some(url),
            thumbnail,
            ..MetaTrailer::default()
        });
    }
    from_legacy.extend(from_streams);
    // Direct URLs play without the YouTube resolver, so they come first.
    from_legacy.sort_by_key(|trailer| trailer.url.is_none());
    from_legacy
}

fn legacy_trailers(
    object: &Map<String, Value>,
    names: &std::collections::HashMap<String, String>,
) -> Vec<MetaTrailer> {
    array(object, "trailers")
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|trailer| {
            let key = crate::json::text(trailer, "key")
                .or_else(|| crate::json::text(trailer, "source"))
                .or_else(|| crate::json::text(trailer, "ytId"))
                .or_else(|| crate::json::text(trailer, "ytid"));
            let Some(key) = key else {
                return direct_url_trailer(trailer);
            };
            Some(MetaTrailer {
                id: crate::json::text(trailer, "id").unwrap_or_else(|| key.clone()),
                name: crate::json::text(trailer, "name")
                    .or_else(|| names.get(&key).cloned())
                    .unwrap_or_else(|| "Trailer".to_string()),
                site: crate::json::text(trailer, "site").unwrap_or_else(|| "YouTube".to_string()),
                size: crate::json::long(trailer, "size"),
                kind: crate::json::text(trailer, "type").unwrap_or_else(|| "Trailer".to_string()),
                official: boolean(trailer, "official").unwrap_or(false),
                published_at: crate::json::text(trailer, "published_at")
                    .or_else(|| crate::json::text(trailer, "publishedAt")),
                season_number: int(trailer, "seasonNumber").or_else(|| int(trailer, "season_number")),
                display_name: crate::json::text(trailer, "displayName"),
                key,
                ..MetaTrailer::default()
            })
        })
        .collect()
}

fn direct_url_trailer(trailer: &Map<String, Value>) -> Option<MetaTrailer> {
    let url = crate::json::text(trailer, "url").filter(|url| is_http(url))?;
    let name = ["title", "name", "description"]
        .iter()
        .find_map(|field| crate::json::text(trailer, field))
        .unwrap_or_else(|| "Trailer".to_string());
    Some(MetaTrailer {
        id: url.clone(),
        key: url.clone(),
        name,
        site: "Direct".to_string(),
        kind: crate::json::text(trailer, "type").unwrap_or_else(|| "Trailer".to_string()),
        url: Some(url),
        thumbnail: crate::json::text(trailer, "thumbnail"),
        ..MetaTrailer::default()
    })
}

fn is_http(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

#[cfg(test)]
mod tests {
    use super::*;

    const META: &str = r#"{
        "meta": {
            "id": "tt0903747",
            "type": "series",
            "name": "Fixture Show",
            "imdb_id": "tt0903747",
            "poster": "poster.jpg",
            "background": "bg.jpg",
            "description": "A fixture",
            "releaseInfo": "2008-2013",
            "lastAirDate": "2013-09-29",
            "status": "Ended",
            "imdbRating": "9.5",
            "ageRating": "16",
            "runtime": "49 min",
            "genres": ["Crime", "Drama"],
            "director": "Vince Gilligan",
            "writer": ["Vince Gilligan", "Peter Gould"],
            "cast": "Bryan Cranston, Aaron Paul",
            "country": "United States",
            "awards": "Won 16 Primetime Emmys",
            "language": "English",
            "website": "https://example.invalid",
            "behaviorHints": {"hasScheduledVideos": true, "defaultVideoId": "tt0903747:1:1"},
            "links": [
                {"name": "Bryan Cranston", "category": "cast", "url": "https://imdb.invalid/nm1"},
                {"name": "Vince Gilligan", "category": "director", "url": "https://imdb.invalid/nm2"}
            ],
            "app_extras": {
                "cast": [{"name": "Bryan Cranston", "character": "Walter White", "photo": "p.jpg", "tmdbId": 1}],
                "seasonPosters": {"1": "s1.jpg", "2": "s2.jpg"}
            },
            "trailers": [{"source": "ytkey1", "name": "Official trailer", "site": "YouTube"}],
            "videos": [
                {"id": "tt0903747:1:1", "title": "Pilot", "season": 1, "episode": 1,
                 "released": "2008-01-20", "runtime": "58 min", "rating": 9.0,
                 "imdb_id": "tt0959621", "imdbSeason": 1, "imdbEpisode": 1},
                {"id": "tt0903747:1:2", "name": "Cat's in the Bag", "season": 1, "episode": 2},
                {"id": "tt0903747:0:1", "title": "Special", "season": 0, "episode": 1}
            ]
        }
    }"#;

    #[test]
    fn parses_details_seasons_and_cast() {
        let meta = parse_meta(META).unwrap();
        assert_eq!(meta.id, "tt0903747");
        assert_eq!(meta.name, "Fixture Show");
        assert_eq!(meta.age_rating.as_deref(), Some("16"));
        assert_eq!(meta.director, vec!["Vince Gilligan"]);
        assert_eq!(meta.writer, vec!["Vince Gilligan", "Peter Gould"]);
        // The linked cast entry fills the role and photo of the top-level name.
        assert_eq!(meta.cast.len(), 2);
        assert_eq!(meta.cast[0].name, "Bryan Cranston");
        assert_eq!(meta.cast[0].role.as_deref(), Some("Walter White"));
        assert_eq!(meta.cast[0].photo.as_deref(), Some("p.jpg"));
        assert!(meta.has_scheduled_videos);
        assert_eq!(meta.default_video_id.as_deref(), Some("tt0903747:1:1"));
        assert_eq!(meta.videos.len(), 3);
        assert_eq!(meta.videos[0].runtime, Some(58));
        assert_eq!(meta.videos[0].rating, Some(9.0));
        assert_eq!(meta.videos[0].imdb_id.as_deref(), Some("tt0959621"));
        // Specials come last.
        assert_eq!(meta.seasons(), vec![1, 0]);
        assert_eq!(meta.episodes_of(1).len(), 2);
        assert_eq!(
            meta.season_posters,
            vec![(1, "s1.jpg".to_string()), (2, "s2.jpg".to_string())]
        );
        assert_eq!(meta.trailers.len(), 1);
        assert_eq!(meta.trailers[0].key, "ytkey1");
        assert_eq!(meta.trailers[0].name, "Official trailer");
    }

    #[test]
    fn accepts_bare_meta_and_data_envelopes() {
        let bare = r#"{"id":"tt1","type":"movie","name":"One"}"#;
        assert_eq!(parse_meta(bare).unwrap().id, "tt1");
        let data = r#"{"data":{"meta":{"id":"tt2","type":"movie","name":"Two"}}}"#;
        assert_eq!(parse_meta(data).unwrap().id, "tt2");
        let direct_data = r#"{"data":{"id":"tt3","type":"movie","name":"Three"}}"#;
        assert_eq!(parse_meta(direct_data).unwrap().id, "tt3");
    }

    #[test]
    fn rejects_payloads_without_a_meta_object() {
        assert!(matches!(parse_meta("[]"), Err(AddonError::Meta(_))));
        assert!(
            parse_meta(r#"{"metas":[]}"#)
                .unwrap_err()
                .to_string()
                .contains("valid meta")
        );
        assert!(
            parse_meta(r#"{"meta":{"type":"movie","name":"No id"}}"#)
                .unwrap_err()
                .to_string()
                .contains("id")
        );
    }
}
