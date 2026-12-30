use crate::simkl::projections::simkl_poster_url;
use crate::tracking::SimklAnimeIdPreference;
use crate::trakt_ids::{TraktExternalIds, normalize_trakt_content_id, parse_trakt_content_ids};
use crate::trakt_library::TraktImagesDto;
use nuvio_core::meta::MetaPreview;
use serde_json::Value;
use std::collections::HashSet;

#[cfg(test)]
mod tests;

fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(raw) if !raw.trim().is_empty() => Some(raw.trim().into()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

pub fn kind(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "movie" | "film" => Some("movie"),
        "tv" | "tvshow" | "show" | "series" => Some("show"),
        _ => None,
    }
}

pub fn trakt_direct(raw: &str) -> Option<String> {
    let raw = raw.trim();
    raw.split([':', '/', '?', '&'])
        .find(|part| part.len() > 2 && part.to_ascii_lowercase().starts_with("tt"))
        .map(str::to_owned)
        .or_else(|| parse_trakt_content_ids(raw).trakt.map(|id| id.to_string()))
        .or_else(|| raw.parse::<u64>().ok().map(|id| id.to_string()))
}

pub fn trakt_search(rows: &Value, kind: &str) -> Option<String> {
    let row = rows.as_array()?.iter().find(|row| {
        row["type"]
            .as_str()
            .is_some_and(|value| value.eq_ignore_ascii_case(kind))
    })?;
    let ids = &row[kind]["ids"];
    ["imdb", "trakt", "slug"].iter().find_map(|key| text(&ids[key]))
}

pub fn trakt_items(rows: &Value, kind: &str) -> Vec<MetaPreview> {
    let mut seen = HashSet::new();
    let movie = kind == "movie";
    let kind = if movie { "movie" } else { "series" };
    rows.as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let name = text(&row["title"]).or_else(|| text(&row["original_title"]))?;
            let ids: TraktExternalIds = serde_json::from_value(row["ids"].clone()).ok()?;
            let fallback = ids
                .slug
                .as_deref()
                .filter(|slug| !slug.trim().is_empty())
                .map(|slug| format!("{kind}:{slug}"));
            let id = normalize_trakt_content_id(Some(&ids), fallback.as_deref());
            if id.is_empty() || !seen.insert(id.clone()) {
                return None;
            }
            let images: TraktImagesDto = serde_json::from_value(row["images"].clone()).unwrap_or_default();
            let date = text(&row[if movie { "released" } else { "first_aired" }]);
            Some(MetaPreview {
                id,
                kind: kind.into(),
                name,
                poster: images.best_poster(),
                banner: images.best_backdrop(),
                logo: images.best_logo(),
                description: text(&row["overview"]),
                release_info: text(&row["year"])
                    .or_else(|| date.as_ref().map(|value| value.chars().take(4).collect())),
                raw_release_date: date,
                imdb_rating: row["rating"]
                    .as_f64()
                    .map(|rating| format!("{:.1}", (rating * 10.).round() / 10.)),
                genres: serde_json::from_value(row["genres"].clone()).unwrap_or_default(),
                ..Default::default()
            })
        })
        .take(20)
        .collect()
}

pub fn simkl_param(raw: &str) -> Option<(String, String)> {
    let raw = raw.trim();
    if raw.starts_with("tt") {
        return Some(("imdb".into(), raw.split(':').next()?.into()));
    }
    let (source, id) = raw.split_once(':')?;
    let source = source.to_ascii_lowercase();
    (!id.trim().is_empty()
        && matches!(
            source.as_str(),
            "tmdb" | "tvdb" | "mal" | "anidb" | "anilist" | "kitsu" | "simkl" | "imdb"
        ))
    .then(|| (source, id.into()))
}

fn simkl_row_type(row: &Value) -> String {
    row["type"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

pub fn simkl_target(rows: &Value, hint: &str) -> Option<String> {
    let rows = rows.as_array()?;
    let hint = hint.trim().to_ascii_lowercase();
    let row = rows
        .iter()
        .find(|row| match hint.as_str() {
            "show" | "series" | "tv" | "tvshow" => matches!(simkl_row_type(row).as_str(), "show" | "tv"),
            _ => simkl_row_type(row) == hint,
        })
        .or_else(|| rows.first())?;
    let endpoint = match simkl_row_type(row).as_str() {
        "movie" => "movies",
        "show" => "tv",
        _ => "anime",
    };
    let id = text(&row["ids"]["simkl"])?.parse::<u64>().ok()?;
    Some(format!("/{endpoint}/{id}"))
}

fn simkl_id(row: &Value, preference: SimklAnimeIdPreference) -> Option<String> {
    let preferred: &[&str] = if simkl_row_type(row) == "anime" {
        match preference {
            SimklAnimeIdPreference::Mal => &["mal", "kitsu", "anidb"],
            SimklAnimeIdPreference::Kitsu => &["kitsu", "mal", "anidb"],
            SimklAnimeIdPreference::Tvdb => &["tvdb"],
            SimklAnimeIdPreference::Imdb => &[],
        }
    } else {
        &[]
    };
    preferred
        .iter()
        .copied()
        .chain([
            "imdb", "tmdb", "tvdb", "mal", "anilist", "kitsu", "anidb", "simkl",
        ])
        .find_map(|key| {
            let value = text(&row["ids"][key])?;
            Some(if key == "imdb" {
                value
            } else {
                format!("{key}:{value}")
            })
        })
}

pub fn simkl_items(detail: &Value, preference: SimklAnimeIdPreference) -> Vec<MetaPreview> {
    let mut rows: Vec<_> = detail["users_recommendations"]
        .as_array()
        .into_iter()
        .flatten()
        .take(20)
        .collect();
    for row in detail["similar"].as_array().into_iter().flatten() {
        if rows.len() == 20 {
            break;
        }
        if !rows
            .iter()
            .any(|other| other["ids"]["simkl"] == row["ids"]["simkl"])
        {
            rows.push(row);
        }
    }
    let mut seen = HashSet::new();
    rows.into_iter()
        .filter_map(|row| {
            let id = simkl_id(row, preference)?;
            let name = text(&row["en_title"]).or_else(|| text(&row["title"]))?;
            let year = text(&row["year"])?;
            let row_type = simkl_row_type(row);
            let kind = if row_type == "movie"
                || row["anime_type"]
                    .as_str()
                    .is_some_and(|value| value.trim().eq_ignore_ascii_case("movie"))
            {
                "movie"
            } else {
                "series"
            };
            if !seen.insert((kind, id.clone())) {
                return None;
            }
            let banner = [("fanart", "fanart"), ("poster", "posters")]
                .into_iter()
                .find_map(|(key, dir)| {
                    let path = row[key].as_str()?.trim().trim_matches('/');
                    (!path.is_empty())
                        .then(|| format!("https://wsrv.nl/?url=https://simkl.in/{dir}/{path}_w.webp&q=90"))
                });
            Some(MetaPreview {
                id,
                name,
                kind: kind.into(),
                poster: simkl_poster_url(row["poster"].as_str()),
                banner,
                release_info: Some(year),
                ..Default::default()
            })
        })
        .collect()
}
