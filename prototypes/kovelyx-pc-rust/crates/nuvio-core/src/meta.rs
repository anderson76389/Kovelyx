//! Catalog and metadata models (`HomeModels.kt`, `MetaDetailsModels.kt`, `RuntimeFormat.kt`).

use serde::{Deserialize, Serialize};

use crate::streams::StreamItem;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PosterShape {
    #[default]
    Poster,
    Square,
    Landscape,
}

impl PosterShape {
    /// Addon `posterShape` values (`square`, `landscape`, anything else is a 2:3 poster).
    pub fn from_addon(value: Option<&str>) -> Self {
        match value.map(str::to_ascii_lowercase).as_deref() {
            Some("square") => PosterShape::Square,
            Some("landscape") => PosterShape::Landscape,
            _ => PosterShape::Poster,
        }
    }
}

/// A catalog item (`MetaPreview`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaPreview {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub poster: Option<String>,
    pub banner: Option<String>,
    pub logo: Option<String>,
    pub poster_shape: PosterShape,
    pub description: Option<String>,
    pub release_info: Option<String>,
    pub raw_release_date: Option<String>,
    pub imdb_rating: Option<String>,
    pub genres: Vec<String>,
    pub landscape_poster: Option<String>,
    pub runtime: Option<String>,
    pub status: Option<String>,
    /// `popularity` (TMDB person credits; sorts the person page's Popular rail).
    #[serde(default)]
    pub popularity: Option<f64>,
}

impl MetaPreview {
    /// `stableKey()`: `type:id`.
    pub fn stable_key(&self) -> String {
        format!("{}:{}", self.kind, self.id)
    }
}

/// `MetaDetails`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaDetails {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub imdb_id: Option<String>,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub logo: Option<String>,
    pub description: Option<String>,
    pub release_info: Option<String>,
    pub last_air_date: Option<String>,
    pub status: Option<String>,
    pub imdb_rating: Option<String>,
    /// `externalRatings`: the MDBList ratings of the enabled providers, in priority order.
    #[serde(default)]
    pub external_ratings: Vec<MetaExternalRating>,
    pub age_rating: Option<String>,
    pub runtime: Option<String>,
    pub genres: Vec<String>,
    pub director: Vec<String>,
    pub writer: Vec<String>,
    pub cast: Vec<MetaPerson>,
    pub production_companies: Vec<MetaCompany>,
    pub networks: Vec<MetaCompany>,
    pub country: Option<String>,
    pub awards: Option<String>,
    pub language: Option<String>,
    pub website: Option<String>,
    pub has_scheduled_videos: bool,
    pub default_video_id: Option<String>,
    pub more_like_this: Vec<MetaPreview>,
    pub more_like_this_source: Option<MoreLikeThisSource>,
    pub collection_name: Option<String>,
    pub collection_items: Vec<MetaPreview>,
    pub trailers: Vec<MetaTrailer>,
    pub links: Vec<MetaLink>,
    /// Season number → poster URL.
    pub season_posters: Vec<(i32, String)>,
    pub videos: Vec<MetaVideo>,
}

/// `MetaExternalRating`: one provider's rating (`source` is the MDBList provider id).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaExternalRating {
    pub source: String,
    pub value: f64,
    pub is_certified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaPerson {
    pub name: String,
    pub role: Option<String>,
    pub photo: Option<String>,
    pub tmdb_id: Option<i64>,
}

/// Where `moreLikeThis` came from (`MoreLikeThisSource`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MoreLikeThisSource {
    Tmdb,
    Trakt,
    Simkl,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaCompany {
    pub name: String,
    pub logo: Option<String>,
    pub tmdb_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaLink {
    pub name: String,
    pub category: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaTrailer {
    pub id: String,
    pub key: String,
    pub name: String,
    pub site: String,
    pub size: Option<i64>,
    #[serde(rename = "type")]
    pub kind: String,
    pub official: bool,
    pub published_at: Option<String>,
    pub season_number: Option<i32>,
    pub display_name: Option<String>,
    #[serde(rename = "iso6391")]
    pub iso_639_1: Option<String>,
    pub url: Option<String>,
    pub thumbnail: Option<String>,
    pub from_tmdb: bool,
}

/// An episode or other video of a meta (`MetaVideo`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaVideo {
    pub id: String,
    pub title: String,
    pub released: Option<String>,
    pub available: bool,
    pub thumbnail: Option<String>,
    pub season_poster: Option<String>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub overview: Option<String>,
    pub runtime: Option<i32>,
    pub rating: Option<f64>,
    pub streams: Vec<StreamItem>,
    pub imdb_id: Option<String>,
    pub imdb_season: Option<i32>,
    pub imdb_episode: Option<i32>,
}

/// Season 0 holds specials.
pub const SPECIALS_SEASON_NUMBER: i32 = 0;

impl MetaDetails {
    /// Seasons present in `videos`, sorted, with specials (season 0) last as in the app. What has
    /// neither a season nor a number, such as a trailer, is no episode
    /// (`numberedEpisodesInViewingOrder`).
    pub fn seasons(&self) -> Vec<i32> {
        let mut seasons: Vec<i32> = self.videos.iter().filter_map(MetaVideo::shown_season).collect();
        seasons.sort_unstable();
        seasons.dedup();
        if let Some(position) = seasons.iter().position(|s| *s == SPECIALS_SEASON_NUMBER) {
            let specials = seasons.remove(position);
            seasons.push(specials);
        }
        seasons
    }

    pub fn episodes_of(&self, season: i32) -> Vec<&MetaVideo> {
        let mut episodes: Vec<&MetaVideo> = self
            .videos
            .iter()
            .filter(|v| v.shown_season() == Some(season))
            .collect();
        // `metaVideoSeasonEpisodeComparator`.
        episodes.sort_by(|a, b| {
            let key = |v: &MetaVideo| v.episode.unwrap_or(i32::MAX);
            key(a)
                .cmp(&key(b))
                .then_with(|| {
                    a.released
                        .as_deref()
                        .unwrap_or("")
                        .cmp(b.released.as_deref().unwrap_or(""))
                })
                .then_with(|| a.title.cmp(&b.title))
        });
        episodes
    }
}

impl MetaVideo {
    /// The season an episode is listed under (`normalizeSeasonNumber`).
    pub fn shown_season(&self) -> Option<i32> {
        (self.season.is_some() || self.episode.is_some())
            .then(|| self.season.unwrap_or_default().max(SPECIALS_SEASON_NUMBER))
    }
}

/// `parseRuntimeMinutes`: `1:45`, `1h 45m`, `105 min`, `105`.
pub fn parse_runtime_minutes(raw: Option<&str>) -> Option<i32> {
    let value = raw?.trim();
    if value.is_empty() {
        return None;
    }
    if let Some((hours, minutes)) = value.split_once(':') {
        let (hours, minutes) = (hours.trim(), minutes.trim());
        if !hours.is_empty()
            && hours.chars().all(|c| c.is_ascii_digit())
            && (1..=2).contains(&minutes.len())
            && minutes.chars().all(|c| c.is_ascii_digit())
        {
            return Some(hours.parse::<i32>().ok()? * 60 + minutes.parse::<i32>().ok()?);
        }
    }
    let token = |units: &[&str]| -> Option<i32> {
        let lower = value.to_ascii_lowercase();
        let bytes = lower.as_bytes();
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index].is_ascii_digit() {
                let start = index;
                while index < bytes.len() && bytes[index].is_ascii_digit() {
                    index += 1;
                }
                let number = &lower[start..index];
                let rest = lower[index..].trim_start();
                if units.iter().any(|unit| rest.starts_with(unit)) {
                    return number.parse().ok();
                }
            } else {
                index += 1;
            }
        }
        None
    };
    let hours = token(&["h"]);
    let minutes = token(&["m"]);
    if hours.is_some() || minutes.is_some() {
        return Some(hours.unwrap_or(0).max(0) * 60 + minutes.unwrap_or(0).max(0));
    }
    if value.chars().all(|c| c.is_ascii_digit()) {
        return value.parse::<i32>().ok().map(|m| m.max(0));
    }
    None
}

/// `formatRuntimeFromMinutes` (English): `1h 45m`, `2h`, `45m`.
pub fn format_runtime_minutes(total: i32) -> String {
    if total <= 0 {
        return String::new();
    }
    let (hours, minutes) = (total / 60, total % 60);
    match (hours, minutes) {
        (h, m) if h > 0 && m > 0 => format!("{h}h {m}m"),
        (h, _) if h > 0 => format!("{h}h"),
        (_, m) => format!("{m}m"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_formats_are_parsed_like_upstream() {
        assert_eq!(parse_runtime_minutes(Some("1:45")), Some(105));
        assert_eq!(parse_runtime_minutes(Some("1h 45m")), Some(105));
        assert_eq!(parse_runtime_minutes(Some("2 hours")), Some(120));
        assert_eq!(parse_runtime_minutes(Some("105 min")), Some(105));
        assert_eq!(parse_runtime_minutes(Some("105")), Some(105));
        assert_eq!(parse_runtime_minutes(Some("  ")), None);
        assert_eq!(parse_runtime_minutes(Some("N/A")), None);
        assert_eq!(parse_runtime_minutes(None), None);
        assert_eq!(format_runtime_minutes(105), "1h 45m");
        assert_eq!(format_runtime_minutes(120), "2h");
        assert_eq!(format_runtime_minutes(45), "45m");
        assert_eq!(format_runtime_minutes(0), "");
    }

    #[test]
    fn poster_shapes_and_keys() {
        assert_eq!(PosterShape::from_addon(Some("LANDSCAPE")), PosterShape::Landscape);
        assert_eq!(PosterShape::from_addon(Some("square")), PosterShape::Square);
        assert_eq!(PosterShape::from_addon(Some("regular")), PosterShape::Poster);
        assert_eq!(PosterShape::from_addon(None), PosterShape::Poster);
        let item = MetaPreview {
            id: "tt1".into(),
            kind: "movie".into(),
            name: "A".into(),
            ..MetaPreview::default()
        };
        assert_eq!(item.stable_key(), "movie:tt1");
    }

    #[test]
    fn seasons_put_specials_last_and_sort_episodes() {
        let video = |season, episode| MetaVideo {
            id: format!("s{season}e{episode}"),
            title: "x".into(),
            season: Some(season),
            episode: Some(episode),
            available: true,
            ..MetaVideo::default()
        };
        let meta = MetaDetails {
            videos: vec![video(2, 1), video(0, 1), video(1, 2), video(1, 1)],
            ..MetaDetails::default()
        };
        assert_eq!(meta.seasons(), vec![1, 2, 0]);
        let ids: Vec<&str> = meta.episodes_of(1).iter().map(|v| v.id.as_str()).collect();
        assert_eq!(ids, ["s1e1", "s1e2"]);
    }
}
