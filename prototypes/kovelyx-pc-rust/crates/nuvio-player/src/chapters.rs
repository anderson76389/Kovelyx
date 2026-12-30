//! Port of `PlayerChapters.kt` (`upstream/Dev` @ `3bc13a527`): the container chapter list of the
//! playing file.

/// A chapter of the playing file, as its container lists it (`PlayerChapter`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerChapter {
    pub start_ms: i64,
    pub title: Option<String>,
}

/// Going back within this much of a chapter's start goes to the chapter before, as in mpv.
pub const PREVIOUS_RESTART_THRESHOLD_MS: i64 = 3_000;

/// `PlayerChapters.normalize`: sorted, one per start time, and only when there are at least
/// two (a lone chapter at 0 has nothing to skip to).
pub fn normalize(mut chapters: Vec<PlayerChapter>) -> Vec<PlayerChapter> {
    chapters.retain(|chapter| chapter.start_ms >= 0);
    chapters.sort_by_key(|chapter| chapter.start_ms);
    chapters.dedup_by_key(|chapter| chapter.start_ms);
    if chapters.len() < 2 {
        return Vec::new();
    }
    chapters
}

/// `PlayerChapters.indexAt`: index of the chapter playing at `position_ms`, or -1 before the
/// first one starts.
pub fn index_at(chapters: &[PlayerChapter], position_ms: i64) -> i32 {
    chapters
        .iter()
        .rposition(|chapter| chapter.start_ms <= position_ms)
        .map_or(-1, |index| index as i32)
}

/// `PlayerChapters.nextStartMs`.
pub fn next_start_ms(chapters: &[PlayerChapter], position_ms: i64) -> Option<i64> {
    chapters
        .iter()
        .find(|chapter| chapter.start_ms > position_ms)
        .map(|chapter| chapter.start_ms)
}

/// `PlayerChapters.previousStartMs`: the current chapter's start, or the one before when
/// `position_ms` is right after that start.
pub fn previous_start_ms(chapters: &[PlayerChapter], position_ms: i64) -> Option<i64> {
    let index = index_at(chapters, position_ms);
    if index < 0 {
        return None;
    }
    let index = index as usize;
    let current = chapters[index].start_ms;
    if position_ms - current > PREVIOUS_RESTART_THRESHOLD_MS || index == 0 {
        return Some(current);
    }
    Some(chapters[index - 1].start_ms)
}

/// `mpvChapters`: the chapter list read through a string property getter (`chapter-list/count`,
/// `chapter-list/<i>/time` in seconds and `chapter-list/<i>/title`), as the iOS bridge exposes it.
pub fn mpv_chapters(property: impl Fn(&str) -> Option<String>) -> Vec<PlayerChapter> {
    let Some(count) = property("chapter-list/count").and_then(|value| value.trim().parse::<usize>().ok())
    else {
        return Vec::new();
    };
    (0..count)
        .filter_map(|index| {
            let seconds = property(&format!("chapter-list/{index}/time"))?
                .trim()
                .parse::<f64>()
                .ok()?;
            let title = property(&format!("chapter-list/{index}/title"))
                .map(|title| title.trim().to_string())
                .filter(|title| !title.is_empty());
            Some(PlayerChapter {
                start_ms: (seconds * 1000.0) as i64,
                title,
            })
        })
        .collect()
}

/// Desktop `NativePlayerController.getChapters`: reads the raw mpv string properties without
/// trimming (`toIntOrNull`/`toDoubleOrNull` parsing and `takeIf { isNotBlank() }` on the title).
pub fn desktop_mpv_chapters(property: impl Fn(&str) -> Option<String>) -> Vec<PlayerChapter> {
    let Some(count) = property("chapter-list/count").and_then(|value| value.parse::<i32>().ok()) else {
        return Vec::new();
    };
    if count <= 0 {
        return Vec::new();
    }
    (0..count)
        .filter_map(|index| {
            let seconds = property(&format!("chapter-list/{index}/time"))?
                .parse::<f64>()
                .ok()?;
            let title =
                property(&format!("chapter-list/{index}/title")).filter(|title| !title.trim().is_empty());
            Some(PlayerChapter {
                start_ms: (seconds * 1000.0) as i64,
                title,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chapter(start_ms: i64, title: Option<&str>) -> PlayerChapter {
        PlayerChapter {
            start_ms,
            title: title.map(ToString::to_string),
        }
    }

    #[test]
    fn normalize_sorts_dedupes_and_needs_two_chapters() {
        assert!(normalize(Vec::new()).is_empty());
        assert!(normalize(vec![chapter(0, Some("Chapter 1"))]).is_empty());
        assert!(
            normalize(vec![chapter(-1, None), chapter(0, None)]).is_empty(),
            "negative starts are dropped"
        );
        let normalized = normalize(vec![
            chapter(60_000, Some("B")),
            chapter(0, Some("A")),
            chapter(60_000, Some("dup")),
            chapter(-5, Some("neg")),
        ]);
        assert_eq!(
            normalized,
            vec![chapter(0, Some("A")), chapter(60_000, Some("B"))]
        );
    }

    #[test]
    fn index_next_and_previous_starts() {
        let chapters = vec![chapter(0, None), chapter(60_000, None), chapter(300_000, None)];
        assert_eq!(index_at(&chapters, -1), -1);
        assert_eq!(index_at(&chapters, 0), 0);
        assert_eq!(index_at(&chapters, 59_999), 0);
        assert_eq!(index_at(&chapters, 60_000), 1);
        assert_eq!(index_at(&chapters, 400_000), 2);
        assert_eq!(next_start_ms(&chapters, 0), Some(60_000));
        assert_eq!(next_start_ms(&chapters, 300_000), None);
        assert_eq!(previous_start_ms(&chapters, -1), None);
        assert_eq!(previous_start_ms(&chapters, 0), Some(0));
        // Right after a chapter start (within 3 s) goes to the chapter before.
        assert_eq!(previous_start_ms(&chapters, 60_000), Some(0));
        assert_eq!(previous_start_ms(&chapters, 63_000), Some(0));
        assert_eq!(previous_start_ms(&chapters, 63_001), Some(60_000));
        assert_eq!(previous_start_ms(&chapters, 400_000), Some(300_000));
    }

    #[test]
    fn mpv_chapters_follow_the_string_properties() {
        let titles = [
            ("chapter-list/count", "3"),
            ("chapter-list/0/time", "0"),
            ("chapter-list/0/title", " Opening "),
            ("chapter-list/1/time", "61.5"),
            ("chapter-list/1/title", "   "),
            ("chapter-list/2/time", "bad"),
            ("chapter-list/2/title", "Never"),
        ];
        let chapters = mpv_chapters(|name| {
            titles
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| ToString::to_string(value))
        });
        assert_eq!(
            chapters,
            vec![chapter(0, Some("Opening")), chapter(61_500, None),]
        );
        assert!(mpv_chapters(|_| None).is_empty());
        assert!(
            mpv_chapters(|name| (name == "chapter-list/count").then(|| "not a number".to_string()))
                .is_empty()
        );
    }

    #[test]
    fn desktop_chapters_preserve_raw_titles_and_upstream_parsing() {
        let raw = [
            ("chapter-list/count", "3"),
            ("chapter-list/0/time", "0"),
            ("chapter-list/0/title", " Opening "),
            ("chapter-list/1/time", "61.5"),
            ("chapter-list/1/title", "   "),
            ("chapter-list/2/time", "bad"),
            ("chapter-list/2/title", "Never"),
        ];
        let chapters = desktop_mpv_chapters(|name| {
            raw.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| ToString::to_string(value))
        });
        assert_eq!(
            chapters,
            vec![chapter(0, Some(" Opening ")), chapter(61_500, None)]
        );
        // `toIntOrNull` / `toDoubleOrNull` do not trim whitespace.
        assert!(
            desktop_mpv_chapters(|name| { (name == "chapter-list/count").then(|| " 3 ".to_string()) })
                .is_empty()
        );
        assert!(
            desktop_mpv_chapters(|name| {
                match name {
                    "chapter-list/count" => Some("-1".to_string()),
                    _ => None,
                }
            })
            .is_empty()
        );
    }
}
