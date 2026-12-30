//! `FilenameEpisodeMatcher`: the next episode's file name, built from the current one, for
//! matching a stream more precisely than its binge group alone.

use std::sync::LazyLock;

use fancy_regex::{Captures, Regex};

static S_E: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(S)\s*(\d{1,3})\s*(E)\s*(\d{1,4})").unwrap());
static X: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?<!\d)(\d{1,2})[xX](\d{1,4})").unwrap());
static EP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(E[Pp]?)[.\s]?(\d{1,4})\b").unwrap());
static EXTRACT_S_E: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)S\s*(\d{1,3})\s*E\s*(\d{1,4})").unwrap());
static EXTRACT_EP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bE[Pp]?[.\s]?(\d{1,4})\b").unwrap());

fn first<'a>(regex: &Regex, text: &'a str) -> Option<Captures<'a>> {
    regex.captures(text).ok().flatten()
}

fn group<'a>(captures: &Captures<'a>, index: usize) -> &'a str {
    captures.get(index).map_or("", |m| m.as_str())
}

fn number(captures: &Captures, index: usize) -> Option<i32> {
    group(captures, index).parse().ok()
}

fn pad(value: i32, width: usize) -> String {
    format!("{value:0width$}")
}

fn replace_range(filename: &str, captures: &Captures, replacement: &str) -> String {
    let whole = captures.get(0).expect("match");
    format!(
        "{}{replacement}{}",
        &filename[..whole.start()],
        &filename[whole.end()..]
    )
}

/// `buildNextFilename`.
pub fn build_next_filename(
    filename: &str,
    current_season: Option<i32>,
    current_episode: i32,
    next_season: Option<i32>,
    next_episode: i32,
) -> Option<String> {
    if filename.trim().is_empty() {
        return None;
    }
    // `sXeY`.
    if let Some(season) = current_season
        && let Some(m) = first(&S_E, filename)
        && number(&m, 2) == Some(season)
        && number(&m, 4) == Some(current_episode)
    {
        let replacement = format!(
            "{}{}{}{}",
            group(&m, 1),
            pad(next_season.unwrap_or(season), group(&m, 2).len()),
            group(&m, 3),
            pad(next_episode, group(&m, 4).len())
        );
        return Some(replace_range(filename, &m, &replacement));
    }
    // `seasonXepisode` (the lookbehind keeps 1920x1080 out).
    if let Some(season) = current_season
        && let Some(m) = first(&X, filename)
        && number(&m, 1) == Some(season)
        && number(&m, 2) == Some(current_episode)
    {
        let whole = m.get(0).expect("match");
        let separator = &filename[whole.start() + group(&m, 1).len()..][..1];
        let replacement = format!(
            "{}{separator}{}",
            pad(next_season.unwrap_or(season), group(&m, 1).len()),
            pad(next_episode, group(&m, 2).len())
        );
        return Some(replace_range(filename, &m, &replacement));
    }
    // `episodeOnly`.
    if let Some(m) = first(&EP, filename)
        && number(&m, 2) == Some(current_episode)
    {
        let prefix = group(&m, 1);
        let digits = group(&m, 2);
        let whole = m.get(0).expect("match").as_str();
        let separator = &whole[prefix.len()..whole.len() - digits.len()];
        let replacement = format!("{prefix}{separator}{}", pad(next_episode, digits.len()));
        return Some(replace_range(filename, &m, &replacement));
    }
    None
}

/// `matches`: equal ignoring case, both present.
pub fn matches(candidate: Option<&str>, expected: Option<&str>) -> bool {
    match (candidate, expected) {
        (Some(candidate), Some(expected)) if !candidate.trim().is_empty() && !expected.trim().is_empty() => {
            candidate.to_lowercase() == expected.to_lowercase()
        }
        _ => false,
    }
}

/// `extractSeasonEpisode`.
pub fn extract_season_episode(filename: &str) -> Option<(Option<i32>, i32)> {
    if filename.trim().is_empty() {
        return None;
    }
    if let Some(m) = first(&EXTRACT_S_E, filename) {
        return Some((number(&m, 1), number(&m, 2)?));
    }
    if let Some(m) = first(&X, filename) {
        return Some((number(&m, 1), number(&m, 2)?));
    }
    if let Some(m) = first(&EXTRACT_EP, filename) {
        return Some((None, number(&m, 1)?));
    }
    None
}

/// The expected next file name used by `updateAutoPlayAfterStreamsChanged`.
pub fn expected_next_filename(persisted: &str, season: Option<i32>, episode: Option<i32>) -> String {
    match extract_season_episode(persisted) {
        Some((current_season, current_episode)) => build_next_filename(
            persisted,
            current_season,
            current_episode,
            season,
            episode.unwrap_or(0),
        )
        .unwrap_or_else(|| persisted.to_owned()),
        None => persisted.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_next_file_name() {
        assert_eq!(
            build_next_filename("Show.S01E09.1080p.mkv", Some(1), 9, Some(1), 10).as_deref(),
            Some("Show.S01E10.1080p.mkv")
        );
        assert_eq!(
            build_next_filename("Show 1x09 1920x1080.mkv", Some(1), 9, Some(1), 10).as_deref(),
            Some("Show 1x10 1920x1080.mkv")
        );
        assert_eq!(
            build_next_filename("Show EP.05 720p.mkv", None, 5, None, 6).as_deref(),
            Some("Show EP.06 720p.mkv")
        );
        assert_eq!(
            build_next_filename("Show.S01E09.mkv", Some(2), 9, Some(2), 10),
            None
        );
    }

    #[test]
    fn extracts_and_matches() {
        assert_eq!(extract_season_episode("Show.s02e03.mkv"), Some((Some(2), 3)));
        assert_eq!(extract_season_episode("Show 1920x1080 E07.mkv"), Some((None, 7)));
        assert_eq!(
            expected_next_filename("Show.S02E03.mkv", Some(2), Some(4)),
            "Show.S02E04.mkv"
        );
        assert!(matches(Some("A.MKV"), Some("a.mkv")));
        assert!(!matches(None, Some("a.mkv")));
    }
}
