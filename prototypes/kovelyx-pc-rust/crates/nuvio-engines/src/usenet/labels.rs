//! `UsenetReleaseLabels.kt`: what a release's name says for its result's text, beyond its ranking
//! facts — the streaming service of a web release, its main audio track, the languages it names
//! and its group. Tags are read from the year, episode or resolution on, so words of the title
//! (It, Max, Now) are not taken for tags.

use std::sync::LazyLock;

use super::patterns::Fancy;
use super::ranking::engine::{StreamRankingFacts, take_chars};
use super::ranking::profile::StreamReleaseQuality;
use super::release_values::release_group;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsenetReleaseLabels {
    pub service: Option<String>,
    /// The best audio track it names, with its channels and Atmos: "TrueHD 7.1 Atmos".
    pub audio: Option<String>,
    /// Language codes, upper case: EN, DE, MULTI.
    pub languages: Vec<String>,
    /// The release group, without what a repost or an obfuscated upload adds after it.
    pub group: Option<String>,
}

fn token(value: &str) -> Fancy {
    Fancy::new(&format!("(?i)(?<![a-z0-9])(?:{value})(?![a-z0-9])"))
}

/// Best first; the channels may follow without a separator, as in DDP5.1.
fn audio_codec(value: &str) -> Fancy {
    Fancy::new(&format!(
        "(?i)(?<![a-z0-9])(?:{value})(?:[ ._-]?([1-8])[ ._]([0-2]))?(?![a-z0-9])"
    ))
}

struct Patterns {
    year: Fancy,
    episode: Fancy,
    resolution: Fancy,
    itunes: Fancy,
    services: Vec<(&'static str, Fancy)>,
    codecs: Vec<(&'static str, Fancy)>,
    channels: Fancy,
    channel_count: Fancy,
    atmos: Fancy,
}

static PATTERNS: LazyLock<Patterns> = LazyLock::new(|| Patterns {
    year: Fancy::new("(?<![0-9a-zA-Z])(?:19|20)[0-9]{2}(?![0-9a-zA-Z])"),
    episode: Fancy::new("(?i)(?<![a-z0-9])s[0-9]{1,3}(?:[ ._-]?e[0-9]{1,4})?(?![a-z0-9])"),
    resolution: Fancy::new(
        "(?i)(?<![0-9a-z])(?:2160|1440|1080|720|576|480|360)[pi](?![a-z0-9])|(?<![a-z0-9])(?:4k|uhd)(?![a-z0-9])",
    ),
    itunes: Fancy::new("(?<![A-Za-z0-9])iT(?![A-Za-z0-9])"),
    services: vec![
        ("Prime", token("amzn")),
        ("Netflix", token("nf")),
        ("Apple TV+", token("atvp")),
        ("Disney+", token("dsnp")),
        ("Max", token("hmax|max")),
        ("Hulu", token("hulu")),
        ("Peacock", token("pcok")),
        ("Paramount+", token("pmtp")),
        ("Crunchyroll", token("cr")),
        ("Stan", token("stan")),
    ],
    codecs: vec![
        ("TrueHD", audio_codec("true[ ._-]?hd")),
        ("DTS:X", audio_codec("dts[ ._:-]?x")),
        ("DTS-HD MA", audio_codec("dts[ ._-]?hd[ ._-]?ma|dts[ ._-]?ma")),
        ("DTS-HD", audio_codec("dts[ ._-]?hd(?:[ ._-]?hra)?")),
        ("DD+", audio_codec("ddp|dd\\+|e[ ._-]?ac[ ._-]?3")),
        ("DD", audio_codec("dd|ac[ ._-]?3")),
        ("DTS", audio_codec("dts")),
        ("FLAC", audio_codec("flac")),
        ("LPCM", audio_codec("l?pcm")),
        ("AAC", audio_codec("aac")),
        ("Opus", audio_codec("opus")),
    ],
    channels: Fancy::new("(?<![0-9])(?<![0-9][ ._])([1-8])[ ._]([0-2])(?![0-9])(?![ ._][0-9])"),
    channel_count: token("([2678])ch"),
    atmos: token("atmos"),
});

const KNOWN_CHANNELS: [&str; 6] = ["1.0", "2.0", "2.1", "5.1", "6.1", "7.1"];
const MAX_LISTED_LANGUAGES: usize = 2;

impl UsenetReleaseLabels {
    pub fn parse(title: &str) -> Self {
        let p = &*PATTERNS;
        let bounded = take_chars(title, 2048);
        let tags = Self::tags(bounded);
        // Case matters for iTunes: "iT" is its tag, "IT" or "ITA" Italian.
        let service = if p.itunes.is_match(tags) {
            Some("iTunes".to_owned())
        } else {
            p.services
                .iter()
                .find(|(_, pattern)| pattern.is_match(tags))
                .map(|(name, _)| (*name).to_owned())
        };
        let languages = StreamRankingFacts::languages_of(&p.itunes.replace_all(tags, " "))
            .into_iter()
            .map(|code| code.to_uppercase())
            .collect();
        Self {
            service,
            audio: audio(tags),
            languages,
            group: release_group(bounded),
        }
    }

    /// The name from its year, episode or resolution on; the whole name when it has none of them.
    pub fn tags(title: &str) -> &str {
        let p = &*PATTERNS;
        let starts = [
            p.year
                .find_iter(title)
                .into_iter()
                .find(|found| found.start() > 0)
                .map(|found| found.start()),
            p.episode.find(title).map(|found| found.start()),
            p.resolution.find(title).map(|found| found.start()),
        ];
        match starts.into_iter().flatten().min() {
            Some(start) => &title[start..],
            None => title,
        }
    }

    /// The quality as release names write it; `None` when the name does not say.
    pub fn quality(quality: StreamReleaseQuality) -> Option<&'static str> {
        match quality {
            StreamReleaseQuality::Remux => Some("Remux"),
            StreamReleaseQuality::Bluray => Some("BluRay"),
            StreamReleaseQuality::WebDl => Some("WEB-DL"),
            StreamReleaseQuality::Webrip => Some("WEBRip"),
            StreamReleaseQuality::Hdtv => Some("HDTV"),
            StreamReleaseQuality::Dvd => Some("DVD"),
            StreamReleaseQuality::Cam => Some("CAM"),
            StreamReleaseQuality::Unknown => None,
        }
    }

    /// Dolby Vision and the best HDR format named: "DV HDR10+".
    pub fn visual(visual: &std::collections::BTreeSet<String>) -> Option<String> {
        let hdr = if visual.contains("HDR10_PLUS") {
            Some("HDR10+")
        } else if visual.contains("HDR") {
            Some("HDR")
        } else {
            None
        };
        let parts: Vec<&str> = [visual.contains("DV").then_some("DV"), hdr]
            .into_iter()
            .flatten()
            .collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    }

    pub fn codec(codec: &str) -> Option<String> {
        (codec != "UNKNOWN").then(|| codec.to_owned())
    }

    /// The language codes joined, at most two: "EN+DE", or "EN+JA +5" for a release of seven.
    pub fn languages_text(codes: &[String]) -> Option<String> {
        if codes.is_empty() {
            None
        } else if codes.len() <= MAX_LISTED_LANGUAGES {
            Some(codes.join("+"))
        } else {
            Some(format!(
                "{} +{}",
                codes[..MAX_LISTED_LANGUAGES].join("+"),
                codes.len() - MAX_LISTED_LANGUAGES
            ))
        }
    }
}

fn audio(tags: &str) -> Option<String> {
    let p = &*PATTERNS;
    let found = p
        .codecs
        .iter()
        .find_map(|(name, pattern)| pattern.captures(tags).map(|captures| (*name, captures)));
    let channels = found
        .as_ref()
        .and_then(|(_, captures)| {
            captures
                .get(1)
                .filter(|first| !first.as_str().is_empty())
                .map(|first| {
                    format!(
                        "{}.{}",
                        first.as_str(),
                        captures.get(2).map_or("", |m| m.as_str())
                    )
                })
        })
        .or_else(|| {
            p.channels
                .captures_iter(tags)
                .into_iter()
                .map(|captures| format!("{}.{}", &captures[1], &captures[2]))
                .find(|channels| KNOWN_CHANNELS.contains(&channels.as_str()))
        })
        .or_else(|| {
            p.channel_count.captures(tags).and_then(|captures| {
                match &captures[1] {
                    "2" => Some("2.0"),
                    "6" => Some("5.1"),
                    "7" => Some("6.1"),
                    "8" => Some("7.1"),
                    _ => None,
                }
                .map(str::to_owned)
            })
        });
    let parts: Vec<String> = [
        found.map(|(name, _)| name.to_owned()),
        channels,
        p.atmos.is_match(tags).then(|| "Atmos".to_owned()),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    // `UsenetReleaseLabelsTest`.
    #[test]
    fn reads_service_audio_languages_and_group() {
        let labels = UsenetReleaseLabels::parse("Max.2024.1080p.AMZN.WEB-DL.DDP5.1.Atmos.H.264-ROEN-xpost");
        assert_eq!(labels.service.as_deref(), Some("Prime"));
        assert_eq!(labels.audio.as_deref(), Some("DD+ 5.1 Atmos"));
        assert_eq!(labels.group.as_deref(), Some("ROEN"));
        let itunes = UsenetReleaseLabels::parse("Movie.2023.2160p.iT.WEB-DL.DTS-HD.MA.7.1.ITA.ENG-GRP");
        assert_eq!(itunes.service.as_deref(), Some("iTunes"));
        assert_eq!(itunes.audio.as_deref(), Some("DTS-HD MA 7.1"));
        assert_eq!(itunes.languages, ["EN", "IT"]);
        assert_eq!(release_group("Movie.2020.1080p.WEB-DL"), None);
        assert_eq!(
            release_group("Movie.2020.BluRay-D-Z0N3.mkv"),
            Some("D-Z0N3".into())
        );
        let channels = UsenetReleaseLabels::parse("Show.S01E01.1080p.WEB.TrueHD.Atmos.7.1-GRP");
        assert_eq!(channels.audio.as_deref(), Some("TrueHD 7.1 Atmos"));
        assert_eq!(
            UsenetReleaseLabels::parse("Movie.2020.720p.HDTV.AAC.6CH-GRP")
                .audio
                .as_deref(),
            Some("AAC 5.1")
        );
    }

    #[test]
    fn title_words_are_not_tags() {
        assert_eq!(UsenetReleaseLabels::tags("Max.Payne.2008.1080p"), "2008.1080p");
        assert_eq!(
            UsenetReleaseLabels::parse("Max.Payne.2008.1080p.BluRay-GRP").service,
            None
        );
        assert_eq!(UsenetReleaseLabels::tags("1917.2019.1080p"), "2019.1080p");
        assert_eq!(
            UsenetReleaseLabels::languages_text(&["EN".into(), "JA".into(), "DE".into()]).as_deref(),
            Some("EN+JA +1")
        );
        assert_eq!(
            UsenetReleaseLabels::visual(&["DV".to_owned(), "HDR10_PLUS".to_owned(), "HDR".to_owned()].into())
                .as_deref(),
            Some("DV HDR10+")
        );
    }
}
