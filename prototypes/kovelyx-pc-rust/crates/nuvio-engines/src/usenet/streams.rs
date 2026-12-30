//! `UsenetStreams.kt` and the id helpers of `BuiltInUsenetVideoIds.kt`: the built-in Usenet group
//! among the addon groups.

use std::sync::LazyLock;

use regex::Regex;

/// `BUILT_IN_USENET_GROUP_ID`: the source id of the built-in Usenet group among the addon groups.
pub const BUILT_IN_USENET_GROUP_ID: &str = "builtin:usenet";

/// `BUILT_IN_USENET_GROUP_NAME`: like an addon's name, it is not translated.
pub const BUILT_IN_USENET_GROUP_NAME: &str = "Built-in Usenet";

/// `USENET_BADGE_STYLE_LABEL`: a badge drawn as its name in its colours rather than as an image.
pub const USENET_BADGE_STYLE_LABEL: &str = "label";

/// On a release whose articles were missing or damaged when it was last tried.
pub const USENET_BADGE_UNAVAILABLE: &str = "UNAVAILABLE";

/// On a release that showed its first frame recently with these providers.
pub const USENET_BADGE_AVAILABLE: &str = "AVAILABLE";

/// On a release holding a whole season or several, whose size is not the episode's.
pub const USENET_BADGE_SEASON_PACK: &str = "SEASON PACK";

/// `USENET_SIBLING_BADGE`: "E02 FAILED" or "E02 PLAYED", how another episode of the same upload went.
pub static USENET_SIBLING_BADGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"E(\d+) (FAILED|PLAYED)").expect("sibling badge"));

/// `BUILT_IN_USENET_TYPES`: the content types the built-in Usenet search covers.
pub const BUILT_IN_USENET_TYPES: [&str; 4] = ["movie", "series", "tv", "show"];

/// Kotlin's `String.toIntOrNull`.
fn kotlin_int(value: &str) -> Option<i32> {
    value.parse::<i32>().ok()
}

/// `episodeNumbers`: season and episode from an episode video id (tt123:1:2, tmdb:10:1:2); nones
/// when it has none.
pub fn episode_numbers(video_id: &str) -> (Option<i32>, Option<i32>) {
    let parts: Vec<&str> = video_id.split(':').collect();
    let needed = if video_id.starts_with("tmdb:") { 4 } else { 3 };
    if parts.len() < needed {
        return (None, None);
    }
    (
        kotlin_int(parts[parts.len() - 2]),
        kotlin_int(parts[parts.len() - 1]),
    )
}

/// `builtInUsenetCanSearch`: whether the built-in search can look up `video_id` — a movie, or an
/// episode that names its season and episode. A series id alone is not searched, so it must not
/// count as playable.
pub fn built_in_usenet_can_search(content_type: &str, video_id: &str) -> bool {
    can_search(content_type, video_id, None, None)
}

/// `UsenetStreamSource.canSearch`.
pub fn can_search(content_type: &str, video_id: &str, season: Option<i32>, episode: Option<i32>) -> bool {
    let kind = content_type.to_lowercase();
    if !BUILT_IN_USENET_TYPES.contains(&kind.as_str()) {
        return false;
    }
    if kind == "movie" {
        return true;
    }
    let (from_season, from_episode) = episode_numbers(video_id);
    let season = season.or(from_season);
    let episode = episode.or(from_episode);
    season.is_some_and(|s| s >= 0) && episode.is_some_and(|e| e >= 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movies_and_numbered_episodes_can_be_searched() {
        assert!(can_search("movie", "tt1", None, None));
        assert!(can_search("Series", "tt1:1:2", None, None));
        assert!(can_search("series", "tmdb:10:0:1", None, None));
        assert!(!can_search("series", "tmdb:10:1", None, None));
        assert!(!can_search("series", "tt1", None, None));
        assert!(can_search("series", "tt1", Some(2), Some(3)));
        assert!(!can_search("series", "tt1:1:0", None, None));
        assert!(!can_search("channel", "tt1", None, None));
        assert_eq!(episode_numbers("kitsu:1:5"), (Some(1), Some(5)));
        assert_eq!(episode_numbers("tt1:x:5"), (None, Some(5)));
    }
}
