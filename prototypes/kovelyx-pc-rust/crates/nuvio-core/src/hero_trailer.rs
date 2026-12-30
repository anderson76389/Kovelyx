//! `HeroTrailerSelector.kt`: the trailer a hero (details backdrop, poster hover preview, Home
//! banner) plays, and the YouTube URL of a trailer key.

use crate::meta::MetaTrailer;
use std::cmp::Ordering;
use std::collections::HashSet;

/// `MetaTrailer.youtubePlaybackUrl`: the key itself when it is a URL, else its watch URL.
pub fn youtube_playback_url(trailer: &MetaTrailer) -> String {
    if trailer.key.starts_with("http://") || trailer.key.starts_with("https://") {
        trailer.key.clone()
    } else {
        format!("https://www.youtube.com/watch?v={}", trailer.key)
    }
}

/// `isPlayableYouTubeTrailerCandidate`.
fn is_playable_youtube_candidate(trailer: &MetaTrailer) -> bool {
    !trailer.key.trim().is_empty() && trailer.site.eq_ignore_ascii_case("YouTube")
}

/// `heroTrailerPriority`: film trailers before season trailers, then `Trailer` types and
/// official ones.
fn hero_trailer_priority(trailer: &MetaTrailer) -> i32 {
    let is_series_trailer = trailer.season_number.is_some();
    let is_trailer_type = trailer.kind.eq_ignore_ascii_case("Trailer");
    match (is_series_trailer, is_trailer_type, trailer.official) {
        (false, true, true) => 70,
        (false, true, false) => 60,
        (false, false, true) => 50,
        (false, false, false) => 40,
        (true, true, true) => 30,
        (true, true, false) => 20,
        (true, false, true) => 10,
        (true, false, false) => 0,
    }
}

fn compare(a: &MetaTrailer, b: &MetaTrailer) -> Ordering {
    a.from_tmdb
        .cmp(&b.from_tmdb)
        .then_with(|| a.url.is_some().cmp(&b.url.is_some()))
        .then_with(|| hero_trailer_priority(a).cmp(&hero_trailer_priority(b)))
        .then_with(|| {
            a.published_at
                .as_deref()
                .unwrap_or("")
                .cmp(b.published_at.as_deref().unwrap_or(""))
        })
        .then_with(|| a.size.unwrap_or(0).cmp(&b.size.unwrap_or(0)))
        .then_with(|| a.name.cmp(&b.name))
}

/// `selectHeroTrailer`: among direct-URL and YouTube trailers (first of each key), the greatest
/// by TMDB origin, direct URL, priority, publish date, size and name (the first on a tie).
pub fn select_hero_trailer(trailers: &[MetaTrailer]) -> Option<&MetaTrailer> {
    let mut seen = HashSet::new();
    let mut best: Option<&MetaTrailer> = None;
    for trailer in trailers
        .iter()
        .filter(|trailer| trailer.url.is_some() || is_playable_youtube_candidate(trailer))
        .filter(|trailer| seen.insert(trailer.key.as_str()))
    {
        if best.is_none_or(|current| compare(current, trailer) == Ordering::Less) {
            best = Some(trailer);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Spec<'a> {
        id: &'a str,
        key: Option<&'a str>,
        site: &'a str,
        kind: &'a str,
        official: bool,
        season: Option<i32>,
        published: Option<&'a str>,
        url: Option<&'a str>,
        from_tmdb: bool,
    }

    impl Default for Spec<'_> {
        fn default() -> Self {
            Self {
                id: "",
                key: None,
                site: "YouTube",
                kind: "Trailer",
                official: false,
                season: None,
                published: None,
                url: None,
                from_tmdb: false,
            }
        }
    }

    fn trailer(spec: Spec<'_>) -> MetaTrailer {
        MetaTrailer {
            id: spec.id.into(),
            key: spec.key.unwrap_or(spec.id).into(),
            name: spec.id.into(),
            site: spec.site.into(),
            kind: spec.kind.into(),
            official: spec.official,
            season_number: spec.season,
            published_at: spec.published.map(Into::into),
            url: spec.url.map(Into::into),
            from_tmdb: spec.from_tmdb,
            ..MetaTrailer::default()
        }
    }

    fn selected(trailers: &[MetaTrailer]) -> Option<&str> {
        select_hero_trailer(trailers).map(|trailer| trailer.id.as_str())
    }

    #[test]
    fn selects_official_non_season_youtube_trailer_first() {
        let trailers = [
            trailer(Spec {
                id: "teaser",
                kind: "Teaser",
                official: true,
                published: Some("2026-02-01"),
                ..Spec::default()
            }),
            trailer(Spec {
                id: "season",
                official: true,
                season: Some(2),
                published: Some("2026-03-01"),
                ..Spec::default()
            }),
            trailer(Spec {
                id: "official",
                official: true,
                published: Some("2026-01-01"),
                ..Spec::default()
            }),
        ];
        assert_eq!(selected(&trailers), Some("official"));
    }

    #[test]
    fn falls_back_to_addon_style_youtube_trailer_when_official_flag_is_absent() {
        let trailers = [
            trailer(Spec {
                id: "clip",
                kind: "Clip",
                published: Some("2026-02-01"),
                ..Spec::default()
            }),
            trailer(Spec {
                id: "addon",
                published: Some("2026-01-01"),
                ..Spec::default()
            }),
        ];
        assert_eq!(selected(&trailers), Some("addon"));
    }

    #[test]
    fn uses_season_trailer_when_only_season_trailers_are_available() {
        let trailers = [
            trailer(Spec {
                id: "season-one",
                season: Some(1),
                ..Spec::default()
            }),
            trailer(Spec {
                id: "season-two",
                official: true,
                season: Some(2),
                ..Spec::default()
            }),
        ];
        assert_eq!(selected(&trailers), Some("season-two"));
    }

    #[test]
    fn filters_out_non_youtube_trailers() {
        let trailers = [
            trailer(Spec {
                id: "vimeo",
                site: "Vimeo",
                official: true,
                ..Spec::default()
            }),
            trailer(Spec {
                id: "youtube",
                kind: "Teaser",
                ..Spec::default()
            }),
        ];
        assert_eq!(selected(&trailers), Some("youtube"));
    }

    #[test]
    fn prefers_a_direct_url_trailer_over_youtube_trailers() {
        let trailers = [
            trailer(Spec {
                id: "official",
                official: true,
                ..Spec::default()
            }),
            trailer(Spec {
                id: "direct",
                site: "Direct",
                url: Some("https://cdn.example/trailer.mp4"),
                ..Spec::default()
            }),
        ];
        assert_eq!(selected(&trailers), Some("direct"));
    }

    #[test]
    fn prefers_a_tmdb_trailer_over_a_direct_url_trailer() {
        let trailers = [
            trailer(Spec {
                id: "direct",
                site: "Direct",
                url: Some("https://cdn.example/trailer.mp4"),
                ..Spec::default()
            }),
            trailer(Spec {
                id: "tmdb",
                kind: "Teaser",
                from_tmdb: true,
                ..Spec::default()
            }),
        ];
        assert_eq!(selected(&trailers), Some("tmdb"));
    }

    #[test]
    fn returns_none_for_empty_or_unsupported_trailer_lists() {
        assert_eq!(selected(&[]), None);
        assert_eq!(
            selected(&[trailer(Spec {
                id: "blank",
                key: Some(""),
                ..Spec::default()
            })]),
            None
        );
        assert_eq!(
            selected(&[trailer(Spec {
                id: "other",
                site: "Vimeo",
                ..Spec::default()
            })]),
            None
        );
    }

    #[test]
    fn duplicate_keys_keep_the_first_and_ties_keep_the_first() {
        let trailers = [
            trailer(Spec {
                id: "a",
                key: Some("same"),
                ..Spec::default()
            }),
            trailer(Spec {
                id: "b",
                key: Some("same"),
                official: true,
                ..Spec::default()
            }),
            trailer(Spec {
                id: "c",
                key: Some("other"),
                ..Spec::default()
            }),
        ];
        // "b" is dropped with its key; "a" and "c" tie on everything but the name ("a" < "c").
        assert_eq!(selected(&trailers), Some("c"));
        let tie = [
            trailer(Spec {
                id: "x",
                key: Some("k1"),
                ..Spec::default()
            }),
            trailer(Spec {
                id: "x",
                key: Some("k2"),
                ..Spec::default()
            }),
        ];
        assert_eq!(
            select_hero_trailer(&tie).map(|trailer| trailer.key.as_str()),
            Some("k1")
        );
        assert_eq!(
            youtube_playback_url(&tie[0]),
            "https://www.youtube.com/watch?v=k1"
        );
    }
}
