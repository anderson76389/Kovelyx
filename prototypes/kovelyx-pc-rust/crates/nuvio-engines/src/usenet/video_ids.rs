//! `BuiltInUsenetVideoIds.kt`: the ids a built-in search can look up, and anime catalogs' ids on
//! IMDb.

use std::sync::LazyLock;

use nuvio_core::meta::{MetaDetails, MetaVideo};
use nuvio_core::streams::StreamItem;
use regex::Regex;

/// The anime catalogs whose ids indexers do not know.
pub const ANIME_ID_PREFIXES: [&str; 4] = ["kitsu", "mal", "anilist", "anidb"];

static IMDB_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^tt\d+$").expect("imdb id"));

pub fn is_imdb_id(value: &str) -> bool {
    IMDB_ID.is_match(value)
}

/// `absoluteAnimeEpisodeNumber`: the absolute episode number of an anime catalog's episode id
/// (kitsu:1:5 is episode 5); `None` for any other id.
pub fn absolute_anime_episode_number(video_id: &str) -> Option<i32> {
    let parts: Vec<&str> = video_id.trim().split(':').collect();
    if parts.len() != 3 || !ANIME_ID_PREFIXES.contains(&parts[0].to_lowercase().as_str()) {
        return None;
    }
    if parts[1].trim().is_empty() || parts[1].parse::<i64>().is_err() {
        return None;
    }
    parts[2].parse().ok()
}

/// `ImdbEquivalent`: an anime catalog's episode or film as IMDb knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImdbEquivalent {
    pub imdb_id: String,
    pub season: Option<i32>,
    pub episode: Option<i32>,
}

/// `animeMetaId`: the id of the meta that lists `video_id` when it is an anime catalog's id: an
/// episode's show (kitsu:1 for kitsu:1:5), or the film itself.
pub fn anime_meta_id(video_id: &str, series: bool) -> Option<String> {
    let id = video_id.trim();
    if series {
        absolute_anime_episode_number(id)?;
        return id.rsplit_once(':').map(|(show, _)| show.to_owned());
    }
    let parts: Vec<&str> = id.split(':').collect();
    (parts.len() == 2
        && ANIME_ID_PREFIXES.contains(&parts[0].to_lowercase().as_str())
        && parts[1].parse::<i64>().is_ok())
    .then(|| id.to_owned())
}

/// `contentImdbEquivalent`: `video_id` on IMDb when its title has an IMDb id of its own.
pub fn content_imdb_equivalent(
    content_id: Option<&str>,
    video: Option<&MetaVideo>,
    series: bool,
    season: Option<i32>,
    episode: Option<i32>,
) -> Option<ImdbEquivalent> {
    let imdb = content_id.map(str::trim).filter(|id| is_imdb_id(id))?.to_owned();
    if !series {
        return Some(ImdbEquivalent {
            imdb_id: imdb,
            season: None,
            episode: None,
        });
    }
    let imdb_season = video
        .and_then(|video| video.imdb_season)
        .filter(|season| *season >= 0);
    let imdb_episode = video
        .and_then(|video| video.imdb_episode)
        .filter(|episode| *episode >= 1);
    if let (Some(season), Some(episode)) = (imdb_season, imdb_episode) {
        return Some(ImdbEquivalent {
            imdb_id: imdb,
            season: Some(season),
            episode: Some(episode),
        });
    }
    let own_season = season.filter(|season| *season >= 0)?;
    let own_episode = episode.filter(|episode| *episode >= 1)?;
    Some(ImdbEquivalent {
        imdb_id: imdb,
        season: Some(own_season),
        episode: Some(own_episode),
    })
}

/// `imdbEquivalent`: `video_id` on IMDb, as its anime catalog's `meta` gives it.
pub fn imdb_equivalent(meta: &MetaDetails, video_id: &str, series: bool) -> Option<ImdbEquivalent> {
    if !series {
        return meta
            .imdb_id
            .as_deref()
            .map(str::trim)
            .filter(|id| is_imdb_id(id))
            .map(|id| ImdbEquivalent {
                imdb_id: id.to_owned(),
                season: None,
                episode: None,
            });
    }
    let video = meta.videos.iter().find(|video| video.id == video_id.trim())?;
    let imdb = video
        .imdb_id
        .clone()
        .or_else(|| meta.imdb_id.as_deref().map(|id| id.trim().to_owned()))
        .filter(|id| is_imdb_id(id))?;
    let season = video.imdb_season.filter(|season| *season >= 0)?;
    let episode = video.imdb_episode.filter(|episode| *episode >= 1)?;
    Some(ImdbEquivalent {
        imdb_id: imdb,
        season: Some(season),
        episode: Some(episode),
    })
}

/// `engineEpisode`: the season and episode the engine picks a pack's file by — those the release
/// was searched by when they differ from the episode's own, the episode's otherwise.
pub fn engine_episode(
    stream: &StreamItem,
    season: Option<i32>,
    episode: Option<i32>,
) -> (Option<i32>, Option<i32>) {
    match (stream.usenet_season, stream.usenet_episode) {
        (Some(season), Some(episode)) => (Some(season), Some(episode)),
        _ => (season, episode),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // `BuiltInUsenetVideoIdsTest`.
    #[test]
    fn anime_ids_map_to_their_meta() {
        assert_eq!(absolute_anime_episode_number("kitsu:1:5"), Some(5));
        assert_eq!(absolute_anime_episode_number("tt1:1:5"), None);
        assert_eq!(anime_meta_id("kitsu:12:3", true).as_deref(), Some("kitsu:12"));
        assert_eq!(anime_meta_id("mal:7", false).as_deref(), Some("mal:7"));
        assert_eq!(anime_meta_id("tt1", false), None);
        let video = MetaVideo {
            imdb_season: Some(2),
            imdb_episode: Some(4),
            ..Default::default()
        };
        assert_eq!(
            content_imdb_equivalent(Some("tt9"), Some(&video), true, Some(1), Some(30)),
            Some(ImdbEquivalent {
                imdb_id: "tt9".into(),
                season: Some(2),
                episode: Some(4)
            })
        );
        assert_eq!(
            content_imdb_equivalent(Some("tt9"), None, true, Some(1), Some(30)),
            Some(ImdbEquivalent {
                imdb_id: "tt9".into(),
                season: Some(1),
                episode: Some(30)
            })
        );
        assert_eq!(
            content_imdb_equivalent(Some("kitsu:1"), None, false, None, None),
            None
        );
    }
}
