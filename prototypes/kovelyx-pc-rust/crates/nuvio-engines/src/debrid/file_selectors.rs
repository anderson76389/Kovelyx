//! Port of `DebridFileSelectors.kt`: which file of a provider's torrent listing to play.

use std::sync::LazyLock;

use nuvio_core::streams::StreamClientResolve;
use regex::Regex;

use super::api::{PremiumizeDirectDownloadFileDto, RealDebridTorrentFileDto, TorboxTorrentFileDto};

/// `videoExtensions` (insertion order matters for `removeVideoExtension`).
const VIDEO_EXTENSIONS: [&str; 10] = [
    ".mp4", ".mkv", ".webm", ".avi", ".mov", ".m4v", ".ts", ".m2ts", ".wmv", ".flv",
];

fn ends_with_ignore_case(value: &str, suffix: &str) -> bool {
    value.len() >= suffix.len()
        && value
            .get(value.len() - suffix.len()..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
}

fn equals(a: &str, b: &str, ignore_case: bool) -> bool {
    if ignore_case {
        a.to_lowercase() == b.to_lowercase()
    } else {
        a == b
    }
}

fn ends_with(value: &str, suffix: &str, ignore_case: bool) -> bool {
    if ignore_case {
        value.to_lowercase().ends_with(&suffix.to_lowercase())
    } else {
        value.ends_with(suffix)
    }
}

/// `hasVideoExtension`.
pub fn has_video_extension(value: &str) -> bool {
    VIDEO_EXTENSIONS
        .iter()
        .any(|ext| ends_with_ignore_case(value, ext))
}

/// `removeVideoExtension`.
fn remove_video_extension(value: &str) -> String {
    VIDEO_EXTENSIONS
        .iter()
        .find(|ext| ends_with_ignore_case(value, ext))
        .map(|ext| value[..value.len() - ext.len()].to_string())
        .unwrap_or_else(|| value.to_string())
}

/// `normalizedPath`.
fn normalized_path(value: &str) -> String {
    let replaced = value.trim().replace('\\', "/");
    replaced.strip_prefix('/').map(str::to_string).unwrap_or(replaced)
}

fn after_last_slash(value: &str) -> &str {
    value.rsplit('/').next().unwrap_or(value)
}

/// `normalizeAmpersandConjunction`.
fn normalize_ampersand(value: &str) -> String {
    value.replace(" & ", " and ")
}

/// `matchingFiles`.
fn matching_files<'a, T>(files: &[&'a T], name: &str, path: &dyn Fn(&T) -> String) -> Vec<&'a T> {
    let path_of = |file: &T| normalized_path(&path(file));
    for ignore_case in [false, true] {
        let matches: Vec<&T> = files
            .iter()
            .copied()
            .filter(|file| {
                let file_path = path_of(file);
                equals(&file_path, name, ignore_case)
                    || (name.contains('/') && ends_with(&file_path, &format!("/{name}"), ignore_case))
            })
            .collect();
        if !matches.is_empty() {
            return matches;
        }
    }
    let basename = after_last_slash(name).to_string();
    for ignore_case in [false, true] {
        let matches: Vec<&T> = files
            .iter()
            .copied()
            .filter(|file| equals(after_last_slash(&path_of(file)), &basename, ignore_case))
            .collect();
        if !matches.is_empty() {
            return matches;
        }
    }
    let amp_name = normalize_ampersand(name);
    for ignore_case in [false, true] {
        let matches: Vec<&T> = files
            .iter()
            .copied()
            .filter(|file| {
                let file_path = normalize_ampersand(&path_of(file));
                equals(&file_path, &amp_name, ignore_case)
                    || (amp_name.contains('/') && ends_with(&file_path, &format!("/{amp_name}"), ignore_case))
            })
            .collect();
        if !matches.is_empty() {
            return matches;
        }
    }
    let amp_basename = after_last_slash(&amp_name).to_string();
    for ignore_case in [false, true] {
        let matches: Vec<&T> = files
            .iter()
            .copied()
            .filter(|file| {
                equals(
                    &normalize_ampersand(after_last_slash(&path_of(file))),
                    &amp_basename,
                    ignore_case,
                )
            })
            .collect();
        if !matches.is_empty() {
            return matches;
        }
    }
    Vec::new()
}

/// `matchingReleaseName`.
fn matching_release_name<'a, T>(files: &[&'a T], name: &str, path: &dyn Fn(&T) -> String) -> Vec<&'a T> {
    let normalizers: [fn(&str) -> String; 2] = [|value| value.to_string(), normalize_ampersand];
    for normalize in normalizers {
        let release = normalize(name);
        for ignore_case in [false, true] {
            let matches: Vec<&T> = files
                .iter()
                .copied()
                .filter(|file| {
                    let file = normalize(&remove_video_extension(&normalized_path(&path(file))));
                    if release.contains('/') {
                        equals(&file, &release, ignore_case)
                            || ends_with(&file, &format!("/{release}"), ignore_case)
                    } else {
                        equals(after_last_slash(&file), &release, ignore_case)
                    }
                })
                .collect();
            if !matches.is_empty() {
                return matches;
            }
        }
    }
    Vec::new()
}

/// `buildEpisodePattern`: `SxxEyy` or `XxY`, not inside a longer word or number.
fn episode_matches(file_name: &str, season: i32, episode: i32) -> bool {
    static PATTERN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)s0*(\d+)e0*(\d+)|0*(\d+)x0*(\d+)").expect("episode pattern"));
    let bytes = file_name.as_bytes();
    let mut start = 0;
    while start < file_name.len() {
        let Some(found) = PATTERN.find_at(file_name, start) else {
            return false;
        };
        let captures = PATTERN.captures_at(file_name, found.start()).expect("captures");
        let (s, e) = match (captures.get(1), captures.get(2)) {
            (Some(s), Some(e)) => (s, e),
            _ => (
                captures.get(3).expect("season"),
                captures.get(4).expect("episode"),
            ),
        };
        let before_ok = found.start() == 0 || !bytes[found.start() - 1].is_ascii_alphanumeric();
        let after_ok = bytes.get(e.end()).is_none_or(|byte| !byte.is_ascii_digit());
        if before_ok
            && after_ok
            && s.as_str().parse::<i64>().ok() == Some(i64::from(season))
            && e.as_str().parse::<i64>().ok() == Some(i64::from(episode))
        {
            return true;
        }
        start = found.start() + 1;
        while !file_name.is_char_boundary(start) {
            start += 1;
        }
    }
    false
}

/// `selectDebridFile`.
fn select_debrid_file<'a, T>(
    files: &'a [T],
    resolve: &StreamClientResolve,
    season: Option<i32>,
    episode: Option<i32>,
    path: &dyn Fn(&T) -> String,
    is_playable: &dyn Fn(&T) -> bool,
    size: &dyn Fn(&T) -> i64,
) -> Option<&'a T> {
    let playable: Vec<&T> = files.iter().filter(|file| is_playable(file)).collect();
    if playable.is_empty() {
        return None;
    }

    let mut names: Vec<String> = Vec::new();
    let raw_filename = resolve
        .stream
        .as_ref()
        .and_then(|stream| stream.raw.as_ref())
        .and_then(|raw| raw.filename.clone());
    for name in [resolve.filename.clone(), raw_filename].into_iter().flatten() {
        let normalized = normalized_path(&name);
        if !normalized.trim().is_empty() && !names.contains(&normalized) {
            names.push(normalized);
        }
    }
    for name in &names {
        let matches = matching_files(&playable, name, path);
        if !matches.is_empty() {
            return single(matches);
        }
    }
    // Some addons send the release/folder name without an extension; tried after strict matches.
    for name in &names {
        let matches = matching_release_name(&playable, name, path);
        if !matches.is_empty() {
            return single(matches);
        }
    }

    let episode_pair = match (season.or(resolve.season), episode.or(resolve.episode)) {
        (Some(season), Some(episode)) => Some((season, episode)),
        _ => None,
    };
    if let Some((season, episode)) = episode_pair {
        let matches: Vec<&T> = playable
            .iter()
            .copied()
            .filter(|file| episode_matches(after_last_slash(&normalized_path(&path(file))), season, episode))
            .collect();
        if !matches.is_empty() {
            return single(matches);
        }
    }

    if !names.is_empty() || episode_pair.is_some() {
        return None;
    }

    if let Some(index) = resolve.file_idx {
        return usize::try_from(index)
            .ok()
            .and_then(|index| files.get(index))
            .filter(|file| is_playable(file));
    }

    // `maxByOrNull`: the first of equal maxima.
    let mut best: Option<&T> = None;
    for file in playable {
        if best.is_none_or(|current| size(file) > size(current)) {
            best = Some(file);
        }
    }
    best
}

fn single<T>(matches: Vec<&T>) -> Option<&T> {
    if matches.len() == 1 {
        matches.into_iter().next()
    } else {
        None
    }
}

/// `TorboxFileSelector`.
pub fn select_torbox_file<'a>(
    files: &'a [TorboxTorrentFileDto],
    resolve: &StreamClientResolve,
    season: Option<i32>,
    episode: Option<i32>,
) -> Option<&'a TorboxTorrentFileDto> {
    select_debrid_file(
        files,
        resolve,
        season,
        episode,
        &TorboxTorrentFileDto::display_name,
        &|file| {
            file.mime_type
                .as_deref()
                .is_some_and(|mime| mime.len() >= 6 && mime[..6].eq_ignore_ascii_case("video/"))
                || has_video_extension(&file.display_name())
        },
        &|file| file.size.unwrap_or(0),
    )
}

/// `RealDebridFileSelector`.
pub fn select_real_debrid_file<'a>(
    files: &'a [RealDebridTorrentFileDto],
    resolve: &StreamClientResolve,
    season: Option<i32>,
    episode: Option<i32>,
) -> Option<&'a RealDebridTorrentFileDto> {
    select_debrid_file(
        files,
        resolve,
        season,
        episode,
        &|file| file.path.clone().unwrap_or_default(),
        &|file| has_video_extension(&file.display_name()),
        &|file| file.bytes.unwrap_or(0),
    )
}

/// `PremiumizeDirectDownloadFileSelector`.
pub fn select_premiumize_file<'a>(
    files: &'a [PremiumizeDirectDownloadFileDto],
    resolve: &StreamClientResolve,
    season: Option<i32>,
    episode: Option<i32>,
) -> Option<&'a PremiumizeDirectDownloadFileDto> {
    select_debrid_file(
        files,
        resolve,
        season,
        episode,
        &|file| file.path.clone().unwrap_or_default(),
        &|file| {
            file.link.as_deref().is_some_and(|link| !link.trim().is_empty())
                && has_video_extension(&file.display_name())
        },
        &|file| file.size.unwrap_or(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tb(id: i64, name: &str, size: i64) -> TorboxTorrentFileDto {
        TorboxTorrentFileDto {
            id: Some(id),
            name: Some(name.into()),
            size: Some(size),
            ..TorboxTorrentFileDto::default()
        }
    }

    #[test]
    fn episode_pattern_respects_word_boundaries() {
        assert!(episode_matches("Show.S01E03.1080p.mkv", 1, 3));
        assert!(episode_matches("show 1x03.mkv", 1, 3));
        assert!(!episode_matches("Show.S01E030.mkv", 1, 3));
        assert!(!episode_matches("ShowS01E03.mkv", 1, 3));
        assert!(episode_matches("Show - s1e3.mkv", 1, 3));
        assert!(!episode_matches("Show.S01E13.mkv", 1, 3));
    }

    #[test]
    fn filename_then_episode_then_largest() {
        let files = vec![
            tb(1, "Pack/Show.S01E01.mkv", 10),
            tb(2, "Pack/Show.S01E02.mkv", 30),
            tb(3, "Pack/sample.txt", 99),
        ];
        let named = StreamClientResolve {
            filename: Some("show.s01e01.mkv".into()),
            ..StreamClientResolve::default()
        };
        assert_eq!(
            select_torbox_file(&files, &named, None, None).and_then(|f| f.id),
            Some(1)
        );
        let episode = StreamClientResolve::default();
        assert_eq!(
            select_torbox_file(&files, &episode, Some(1), Some(2)).and_then(|f| f.id),
            Some(2)
        );
        assert_eq!(
            select_torbox_file(&files, &episode, None, None).and_then(|f| f.id),
            Some(2)
        );
        let missing = StreamClientResolve {
            filename: Some("Other.mkv".into()),
            ..StreamClientResolve::default()
        };
        assert!(select_torbox_file(&files, &missing, None, None).is_none());
    }

    #[test]
    fn release_name_without_extension_and_ampersand() {
        let files = vec![tb(1, "Tom & Jerry.mkv", 1), tb(2, "Other.mkv", 2)];
        let resolve = StreamClientResolve {
            filename: Some("Tom and Jerry".into()),
            ..StreamClientResolve::default()
        };
        assert_eq!(
            select_torbox_file(&files, &resolve, None, None).and_then(|f| f.id),
            Some(1)
        );
    }

    #[test]
    fn file_idx_only_without_names() {
        let files = vec![tb(1, "a.mkv", 1), tb(2, "b.txt", 2)];
        let resolve = StreamClientResolve {
            file_idx: Some(1),
            ..StreamClientResolve::default()
        };
        assert!(select_torbox_file(&files, &resolve, None, None).is_none());
        let resolve = StreamClientResolve {
            file_idx: Some(0),
            ..StreamClientResolve::default()
        };
        assert_eq!(
            select_torbox_file(&files, &resolve, None, None).and_then(|f| f.id),
            Some(1)
        );
    }

    #[test]
    fn m2ts_extension_drop_matches_upstream_order() {
        assert_eq!(remove_video_extension("disc.m2ts"), "disc");
        assert_eq!(remove_video_extension("a.TS"), "a");
    }
}
