//! `ReleaseNameValues.kt`: the stream formatter's fields a release or file name gives, under the
//! names and labels a debrid stream uses, for sources that have little more than a name: built-in
//! Usenet releases and media server files. The tags are read from after the title, so that words
//! of the title are not taken for tags.

use std::sync::LazyLock;

use super::patterns::Fancy;
use super::ranking::engine::{StreamRankingFacts, take_chars};
use super::ranking::profile::StreamReleaseQuality;
use crate::debrid::presentation::language_emoji;
use crate::debrid::settings::{
    DebridStreamAudioChannel, DebridStreamAudioTag, DebridStreamQuality, DebridStreamVisualTag,
};
use crate::debrid::template::{TemplateValue, TemplateValues};

/// Channels written onto a codec, such as DDP5.1 or AAC2.0.
const CH: &str = "(?:[1-9][ ._]?[0-2])?";

fn token(value: &str) -> Fancy {
    Fancy::new(&format!("(?i)(?:^|[^a-z0-9])(?:{value})(?:$|[^a-z0-9])"))
}

fn bounded(value: &str) -> Fancy {
    Fancy::new(&format!("(?i)(?<![0-9a-z])(?:{value})(?![0-9a-z])"))
}

struct Patterns {
    extension: Fancy,
    anime_group: Fancy,
    tag: Fancy,
    year: Fancy,
    episode: Fancy,
    season: Fancy,
    separators: Fancy,
    number: Fancy,
    repost: Fancy,
    group: Fancy,
    dv: Fancy,
    hdr10_plus: Fancy,
    hdr10: Fancy,
    hdr: Fancy,
    hlg: Fancy,
    ten_bit: Fancy,
    imax: Fancy,
    three_d: Fancy,
    sdr: Fancy,
    /// In the order they are shown: the codec, then Atmos.
    audio: Vec<(DebridStreamAudioTag, Fancy)>,
    channels: Fancy,
    editions: Vec<(&'static str, Fancy)>,
    networks: Vec<(&'static str, Fancy)>,
}

static PATTERNS: LazyLock<Patterns> = LazyLock::new(|| {
    use DebridStreamAudioTag as Audio;
    let audio = |value: &str| token(&value.replace("$CH", CH));
    Patterns {
        extension: Fancy::new("(?i)\\.(?:mkv|mp4|m2ts|ts|nzb)$"),
        anime_group: Fancy::new("^\\[[^\\]]{1,40}\\][ ._]*"),
        tag: bounded(
            "[0-9]{3,4}p|4k|uhd|remux|blu[ ._-]?ray|bdrip|brrip|web[ ._-]?dl|web[ ._-]?rip|hdtv|dvdrip|hdrip",
        ),
        year: Fancy::new("(?i)(?<![0-9a-z])((?:19|20)[0-9]{2})(?![0-9a-z])"),
        episode: Fancy::new(
            "(?i)(?<![0-9a-z])s([0-9]{1,2})[ ._-]?e([0-9]{1,3})((?:[ ._-]?e[0-9]{1,3})*)(?![0-9])",
        ),
        season: bounded("s[0-9]{1,2}|season[ ._-]?[0-9]{1,2}"),
        separators: Fancy::new("[._]+"),
        number: Fancy::new("[0-9]+"),
        // What reposts and obfuscated uploads add after the group, and a bracketed tag such as [TGx].
        repost: Fancy::new(
            "(?i)(?:-(?:xpost|repost|postbot|xsp|obfuscated|scrambled|asrequested|alternativetorequested|rakuv[a-z0-9]*|buymore|4p|4planet|chamele0n|whiterev)|\\[[^\\]]{1,20}\\])$",
        ),
        group: Fancy::new("(?i)-((?:D-Z0N3)|[a-z0-9][a-z0-9._]{1,31})$"),
        dv: token("dv|dovi|dolby[ ._-]?vision"),
        hdr10_plus: token("hdr10(?:\\+|plus|p)"),
        hdr10: token("hdr10"),
        hdr: token("hdr"),
        hlg: token("hlg"),
        ten_bit: token("10[ ._-]?bit"),
        imax: token("imax"),
        three_d: token("3d"),
        sdr: token("sdr"),
        audio: vec![
            (Audio::DtsX, audio("dts[ ._:-]?x$CH")),
            (Audio::DtsHdMa, audio("dts[ ._-]?hd[ ._-]?ma$CH")),
            (Audio::DtsHd, audio("dts[ ._-]?hd(?:[ ._-]?hra?)?$CH")),
            (Audio::DtsEs, audio("dts[ ._-]?es$CH")),
            (Audio::Dts, audio("dts$CH")),
            (Audio::Truehd, audio("true[ ._-]?hd$CH")),
            (Audio::DdPlus, audio("ddp$CH|dd\\+$CH|e[ ._-]?ac[ ._-]?3$CH")),
            (Audio::Dd, audio("dd$CH|ac[ ._-]?3$CH")),
            (Audio::Flac, audio("flac$CH")),
            (Audio::Opus, audio("opus$CH")),
            (Audio::Aac, audio("aac$CH")),
            (Audio::Atmos, audio("atmos")),
        ],
        channels: Fancy::new("(?<![0-9])([7652])[ ._]([01])(?![0-9])"),
        editions: vec![
            ("Extended", token("extended")),
            ("Theatrical", token("theatrical")),
            ("Director's Cut", token("director'?s?[ ._-]?cut")),
            ("Remastered", token("remastered")),
            ("Unrated", token("unrated")),
            ("Uncut", token("uncut")),
            ("Criterion", token("criterion")),
        ],
        networks: vec![
            ("Amazon", bounded("amzn")),
            ("Netflix", bounded("nf")),
            ("Disney+", bounded("dsnp")),
            ("Apple TV+", bounded("atvp")),
            ("HBO Max", bounded("hmax")),
            ("Max", bounded("max")),
            ("Hulu", bounded("hulu")),
            ("Peacock", bounded("pcok")),
            ("Paramount+", bounded("pmtp")),
            ("Stan", bounded("stan")),
            ("Crave", bounded("crav")),
        ],
    }
});

fn text_list(values: impl IntoIterator<Item = String>) -> TemplateValue {
    TemplateValue::List(values.into_iter().map(TemplateValue::Text).collect())
}

fn number_list(values: &[i32]) -> TemplateValue {
    TemplateValue::List(
        values
            .iter()
            .map(|value| TemplateValue::Int(i64::from(*value)))
            .collect(),
    )
}

/// `ReleaseNameValues.of`. `labels` are a source's own standard words for the formats, such as a
/// media server's stream descriptions, read with the name's tags. `pack_seasons` are the seasons a
/// whole-season release holds. `facts` are the name's, when already read.
pub fn release_name_values(
    name: &str,
    labels: &str,
    pack_seasons: &[i32],
    facts: Option<&StreamRankingFacts>,
) -> TemplateValues {
    let parsed = parse(name);
    let tags = if labels.trim().is_empty() {
        parsed.rest.clone()
    } else {
        format!("{} {}", parsed.rest, take_chars(labels, 2048))
    };
    let season = parsed.season.or(match pack_seasons {
        [only] => Some(*only),
        _ => None,
    });
    let seasons: Vec<i32> = if pack_seasons.is_empty() {
        season.into_iter().collect()
    } else {
        pack_seasons.to_vec()
    };
    let languages = if tags.is_empty() {
        Vec::new()
    } else {
        StreamRankingFacts::languages_of(&tags)
    };
    let own;
    let facts = match facts {
        Some(facts) => facts,
        None => {
            own = StreamRankingFacts::parse(name);
            &own
        }
    };
    let episodes = &parsed.episodes;
    let season_episode: Vec<String> = season
        .map(|season| {
            episodes
                .iter()
                .map(|episode| format!("S{season:02}E{episode:02}"))
                .collect()
        })
        .unwrap_or_default();
    let joined = |values: &[i32], letter: char| {
        values
            .iter()
            .map(|value| format!("{letter}{value:02}"))
            .collect::<Vec<_>>()
            .join(" • ")
    };
    let editions: Vec<&str> = PATTERNS
        .editions
        .iter()
        .filter(|(_, pattern)| pattern.is_match(&tags))
        .map(|(edition, _)| *edition)
        .collect();
    let network = PATTERNS
        .networks
        .iter()
        .find(|(_, pattern)| pattern.is_match(&tags))
        .map(|(network, _)| (*network).to_owned());

    let mut values = TemplateValues::new();
    values.insert("stream.title", TemplateValue::from(parsed.title.clone()));
    values.insert("stream.year", TemplateValue::from(parsed.year.map(i64::from)));
    values.insert("stream.season", TemplateValue::from(season.map(i64::from)));
    values.insert(
        "stream.episode",
        TemplateValue::from(episodes.first().copied().map(i64::from)),
    );
    values.insert("stream.seasons", number_list(&seasons));
    values.insert("stream.episodes", number_list(episodes));
    values.insert("stream.seasonEpisode", text_list(season_episode));
    values.insert(
        "stream.formattedEpisodes",
        TemplateValue::Text(joined(episodes, 'E')),
    );
    values.insert(
        "stream.formattedSeasons",
        TemplateValue::Text(joined(&seasons, 'S')),
    );
    values.insert(
        "stream.resolution",
        TemplateValue::from((facts.resolution > 0).then(|| format!("{}p", facts.resolution))),
    );
    values.insert("stream.library", TemplateValue::Bool(false));
    values.insert(
        "stream.quality",
        TemplateValue::from(quality(facts.quality).map(|quality| quality.label().to_owned())),
    );
    values.insert("stream.visualTags", text_list(visual_tags(&tags)));
    values.insert("stream.audioTags", text_list(audio_tags(&tags)));
    values.insert("stream.audioChannels", text_list(audio_channels(&tags)));
    values.insert(
        "stream.languageEmojis",
        text_list(languages.iter().map(|language| language_emoji(language))),
    );
    values.insert("stream.languages", text_list(languages));
    values.insert(
        "stream.encode",
        TemplateValue::from((facts.codec != "UNKNOWN").then(|| facts.codec.clone())),
    );
    values.insert("stream.network", TemplateValue::from(network));
    values.insert("stream.releaseGroup", TemplateValue::from(release_group(name)));
    values.insert("stream.duration", TemplateValue::Null);
    values.insert(
        "stream.edition",
        TemplateValue::from((!editions.is_empty()).then(|| editions.join(" "))),
    );
    values.insert("stream.filename", TemplateValue::Text(name.to_owned()));
    values.insert("stream.regexMatched", TemplateValue::List(Vec::new()));
    values.insert("stream.rseMatched", TemplateValue::List(Vec::new()));
    values
}

/// ROEN for Movie.2024.BDRip.x264-ROEN-xpost; `None` when the name ends in no group.
pub fn release_group(name: &str) -> Option<String> {
    let p = &*PATTERNS;
    let mut text = p
        .extension
        .replace_all(take_chars(name, 2048).trim(), "")
        .trim_end_matches(['-', ' '])
        .to_owned();
    loop {
        let shorter = p
            .repost
            .replace_all(&text, "")
            .trim_end_matches(['-', ' '])
            .to_owned();
        if shorter == text {
            break;
        }
        text = shorter;
    }
    // A name ending in WEB-DL has no group.
    if text.to_lowercase().ends_with("web-dl") {
        return None;
    }
    p.group
        .captures(&text)
        .and_then(|captures| captures.get(1))
        .map(|group| group.as_str().to_owned())
}

struct Name {
    title: Option<String>,
    year: Option<i32>,
    season: Option<i32>,
    episodes: Vec<i32>,
    rest: String,
}

/// The title ends where the year, the episode or the first quality tag starts. Of the years before
/// that tag the last is the release year, so a title that holds a year keeps it.
fn parse(release: &str) -> Name {
    let p = &*PATTERNS;
    let text = p.extension.replace_all(take_chars(release, 2048), "");
    let start = p.anime_group.find(&text).map_or(0, |found| found.end());
    let tag = p
        .tag
        .find_from(&text, start)
        .map_or(text.len(), |found| found.start());
    let mut year = None;
    let mut from = start;
    while let Some(found) = p.year.find_from(&text, from) {
        if found.start() > start && found.start() < tag {
            year = Some((found.start(), found.as_str().parse::<i32>().ok()));
        }
        from = found.end();
    }
    // `find(text, start)`, kept only when past it.
    let episode = p
        .episode
        .captures_from(&text, start)
        .filter(|captures| captures.get(0).is_some_and(|found| found.start() > start));
    let season = p
        .season
        .find_from(&text, start)
        .filter(|found| found.start() > start);
    let cut = [
        Some(tag),
        year.map(|(at, _)| at),
        episode
            .as_ref()
            .and_then(|captures| captures.get(0))
            .map(|found| found.start()),
        season.map(|found| found.start()),
    ]
    .into_iter()
    .flatten()
    .min()
    .unwrap_or(text.len());
    // Nothing marks where the title ends: every tag is read from the whole name.
    if cut >= text.len() {
        return Name {
            title: None,
            year: None,
            season: None,
            episodes: Vec::new(),
            rest: text,
        };
    }
    let title = p
        .separators
        .replace_all(text.get(start..cut).unwrap_or_default(), " ")
        .trim_matches([' ', '-', '(', '['])
        .to_owned();
    let group = |index: usize| {
        episode
            .as_ref()
            .and_then(|captures| captures.get(index))
            .map(|found| found.as_str())
    };
    let mut episodes = Vec::new();
    if let Some(first) = group(2).and_then(|value| value.parse().ok()) {
        episodes.push(first);
        episodes.extend(
            p.number
                .find_iter(group(3).unwrap_or_default())
                .into_iter()
                .filter_map(|found| found.as_str().parse::<i32>().ok()),
        );
    }
    Name {
        title: (!title.is_empty()).then_some(title),
        year: year.and_then(|(_, year)| year),
        season: group(1).and_then(|value| value.parse().ok()),
        episodes,
        rest: text[cut..].to_owned(),
    }
}

fn quality(quality: StreamReleaseQuality) -> Option<DebridStreamQuality> {
    match quality {
        StreamReleaseQuality::Remux => Some(DebridStreamQuality::BlurayRemux),
        StreamReleaseQuality::Bluray => Some(DebridStreamQuality::Bluray),
        StreamReleaseQuality::WebDl => Some(DebridStreamQuality::WebDl),
        StreamReleaseQuality::Webrip => Some(DebridStreamQuality::Webrip),
        StreamReleaseQuality::Hdtv => Some(DebridStreamQuality::Hdtv),
        StreamReleaseQuality::Dvd => Some(DebridStreamQuality::Dvdrip),
        StreamReleaseQuality::Cam => Some(DebridStreamQuality::Cam),
        StreamReleaseQuality::Unknown => None,
    }
}

/// One label per format: HDR10+ implies HDR10, and either implies HDR.
fn visual_tags(tags: &str) -> Vec<String> {
    use DebridStreamVisualTag as Visual;
    let p = &*PATTERNS;
    let plus = p.hdr10_plus.is_match(tags);
    let hdr10 = !plus && p.hdr10.is_match(tags);
    [
        p.dv.is_match(tags).then_some(Visual::Dv),
        plus.then_some(Visual::Hdr10Plus),
        hdr10.then_some(Visual::Hdr10),
        (!plus && !hdr10 && p.hdr.is_match(tags)).then_some(Visual::Hdr),
        p.hlg.is_match(tags).then_some(Visual::Hlg),
        p.ten_bit.is_match(tags).then_some(Visual::TenBit),
        p.imax.is_match(tags).then_some(Visual::Imax),
        p.three_d.is_match(tags).then_some(Visual::ThreeD),
        p.sdr.is_match(tags).then_some(Visual::Sdr),
    ]
    .into_iter()
    .flatten()
    .map(|tag| tag.label().to_owned())
    .collect()
}

/// One DTS and one Dolby Digital label each, the most specific: DTS-HD MA also reads as DTS.
fn audio_tags(tags: &str) -> Vec<String> {
    use DebridStreamAudioTag as Audio;
    let dts_family = |tag: Audio| {
        matches!(
            tag,
            Audio::DtsX | Audio::DtsHdMa | Audio::DtsHd | Audio::DtsEs | Audio::Dts
        )
    };
    let found: Vec<Audio> = PATTERNS
        .audio
        .iter()
        .filter(|(_, pattern)| pattern.is_match(tags))
        .map(|(tag, _)| *tag)
        .collect();
    let dts = found.iter().copied().find(|tag| dts_family(*tag));
    found
        .iter()
        .copied()
        .filter(|tag| {
            !(dts_family(*tag) && Some(*tag) != dts) && !(*tag == Audio::Dd && found.contains(&Audio::DdPlus))
        })
        .map(|tag| tag.label().to_owned())
        .collect()
}

fn audio_channels(tags: &str) -> Vec<String> {
    use DebridStreamAudioChannel as Channel;
    let found: Vec<Channel> = PATTERNS
        .channels
        .captures_iter(tags)
        .into_iter()
        .filter_map(|captures| {
            let channels = captures.get(1)?.as_str();
            let lfe = captures.get(2)?.as_str();
            match (channels, lfe) {
                ("7", "1") => Some(Channel::Ch7_1),
                ("6", "1") => Some(Channel::Ch6_1),
                ("5", "1") => Some(Channel::Ch5_1),
                ("2", "0") => Some(Channel::Ch2_0),
                _ => None,
            }
        })
        .collect();
    Channel::default_order()
        .into_iter()
        .filter(|channel| found.contains(channel))
        .map(|channel| channel.label().to_owned())
        .collect()
}
