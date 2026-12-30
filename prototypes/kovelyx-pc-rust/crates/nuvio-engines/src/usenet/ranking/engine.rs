//! `StreamRankingEngine.kt`: release facts, the profile's tiers and rules, and the ranking itself.

use std::collections::{BTreeSet, HashMap};
use std::sync::{LazyLock, Mutex, OnceLock};

use regex::{Regex, RegexBuilder};

use super::profile::{
    StreamRankingAction, StreamRankingCondition, StreamRankingField, StreamRankingKey, StreamRankingOperator,
    StreamRankingProfile, StreamRankingRule, StreamReleaseQuality,
};
use crate::usenet::text::UserPattern;

/// `StreamRankingFacts`: independent of preferences and parsed once for each incoming release.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamRankingFacts {
    pub title: String,
    pub resolution: i32,
    pub quality: StreamReleaseQuality,
    pub codec: String,
    pub visual: BTreeSet<String>,
    pub audio: BTreeSet<String>,
    /// In pattern order, as upstream's `LinkedHashMap` keeps them.
    pub known_languages: Option<Vec<String>>,
    pub group: String,
    pub size_bytes: Option<i64>,
    pub published_at: Option<i64>,
    pub indexer: String,
    pub media_type: String,
    languages: OnceLock<Vec<String>>,
}

impl StreamRankingFacts {
    /// `StreamRankingFacts.parse`.
    pub fn parse(title: &str) -> Self {
        parser().parse(title)
    }

    /// `languagesOf`: the languages `text` names, as codes such as en, ja or multi.
    pub fn languages_of(text: &str) -> Vec<String> {
        parser().languages(text)
    }

    /// `languages`: the known languages, else the ones the title names.
    pub fn languages(&self) -> &[String] {
        self.languages
            .get_or_init(|| {
                self.known_languages
                    .clone()
                    .unwrap_or_else(|| parser().languages(&self.title))
            })
            .as_slice()
    }

    /// `copy(knownLanguages = ...)` and the other per-search facts.
    #[allow(clippy::too_many_arguments)]
    pub fn with_search_facts(
        &self,
        known_languages: Option<Vec<String>>,
        size_bytes: Option<i64>,
        published_at: Option<i64>,
        indexer: &str,
        media_type: &str,
    ) -> Self {
        Self {
            known_languages,
            size_bytes,
            published_at,
            indexer: indexer.to_owned(),
            media_type: media_type.to_owned(),
            languages: OnceLock::new(),
            ..self.clone()
        }
    }
}

impl StreamRankingProfile {
    /// `tierOf`: the first tier `facts` belong to, by position; -1 when none.
    pub fn tier_of(&self, facts: &StreamRankingFacts) -> i32 {
        self.tiers
            .iter()
            .position(|tier| {
                (tier.resolutions.is_empty() || tier.resolutions.contains(&facts.resolution))
                    && (tier.qualities.is_empty() || tier.qualities.contains(&facts.quality))
            })
            .map_or(-1, |index| index as i32)
    }
}

/// Text is bounded before any matcher runs (`title.take(2048)`).
pub(crate) fn take_chars(text: &str, count: usize) -> &str {
    match text.char_indices().nth(count) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

/// `StreamReleaseParser`: fixed patterns, linear in the bounded title.
struct ReleaseParser {
    resolution: Regex,
    uhd: Regex,
    remux: Regex,
    bluray: Regex,
    web_dl: Regex,
    web: Regex,
    web_rip: Regex,
    hdtv: Regex,
    dvd: Regex,
    cam: Regex,
    hevc: Regex,
    avc: Regex,
    av1: Regex,
    dv: Regex,
    hdr: Regex,
    hdr_plus: Regex,
    sdr: Regex,
    atmos: Regex,
    true_hd: Regex,
    dts_hd: Regex,
    ddp: Regex,
    aac: Regex,
    group: Regex,
    anime_group: Regex,
    extension: Regex,
    languages: Vec<(&'static str, Regex)>,
}

fn pattern(value: &str) -> Regex {
    RegexBuilder::new(value)
        .case_insensitive(true)
        .build()
        .expect("release pattern")
}

fn token(value: &str) -> Regex {
    pattern(&format!("(?:^|[^a-z0-9])(?:{value})(?:\\z|[^a-z0-9])"))
}

fn parser() -> &'static ReleaseParser {
    static PARSER: LazyLock<ReleaseParser> = LazyLock::new(|| ReleaseParser {
        resolution: pattern("(?:^|[^0-9])(2160|1440|1080|720|576|480|360)p?(?:\\z|[^0-9])"),
        uhd: token("4k|uhd"),
        remux: token("remux"),
        bluray: token("blu[ ._-]?ray|b[dr]rip|bdremux|b[dr]mv"),
        web_dl: token("web[ ._-]?dl|webdl"),
        web: token("web"),
        web_rip: token("web[ ._-]?rip"),
        hdtv: token("hdtv"),
        dvd: token("dvd|dvdrip|dvdremux"),
        cam: token("cam|hdcam|telesync|telecine|hdts|ts|tc|scr|dvdscr"),
        hevc: token("hevc|[xh][ ._-]?265|h265"),
        avc: token("avc|[xh][ ._-]?264|h264"),
        av1: token("av1"),
        dv: token("dv|dovi|dolby[ ._-]?vision"),
        hdr: token("hdr|hdr10|hdr10plus|hdr10\\+|hlg"),
        hdr_plus: token("hdr10plus|hdr10\\+"),
        sdr: token("sdr"),
        atmos: token("atmos"),
        true_hd: token("true[ ._-]?hd"),
        dts_hd: token("dts[ ._-]?(?:hd|x)"),
        ddp: token("ddp|e[ ._-]?ac3|dd\\+"),
        aac: token("aac"),
        group: pattern("-((?:D-Z0N3)|[a-z0-9][a-z0-9._]{1,31})\\z"),
        anime_group: pattern("^\\[([a-z][a-z0-9 _-]{1,30})\\]"),
        extension: pattern("\\.(?:mkv|mp4|m2ts|ts|nzb)\\z"),
        languages: vec![
            ("en", token("english|eng|en")),
            ("ja", token("japanese|jpn|ja")),
            ("de", token("german|ger|deu|de")),
            ("fr", token("french|fre|fra|vff|vfq|truefrench|fr")),
            ("nl", token("dutch|nld|nederlands|nl")),
            ("es", token("spanish|spa|castellano|es")),
            ("it", token("italian|ita|it")),
            ("pt", token("portuguese|por|ptbr|pt")),
            ("ko", token("korean|kor|ko")),
            ("zh", token("chinese|chi|zho|mandarin|zh")),
            ("hi", token("hindi|hin|hi")),
            ("ru", token("russian|rus|ru")),
            ("uk", token("ukrainian|ukr")),
            ("ar", token("arabic|ara")),
            ("pl", token("polish|pol")),
            ("tr", token("turkish|tur")),
            ("multi", token("multi|multi[ ._-]?audio")),
            ("dual", token("dual|dual[ ._-]?audio")),
        ],
    });
    &PARSER
}

impl ReleaseParser {
    fn languages(&self, title: &str) -> Vec<String> {
        self.languages
            .iter()
            .filter(|(_, pattern)| pattern.is_match(title))
            .map(|(code, _)| (*code).to_owned())
            .collect()
    }

    fn parse(&self, title: &str) -> StreamRankingFacts {
        let bounded = take_chars(title, 2048);
        let text = self.extension.replace(bounded, "").into_owned();
        let has = |pattern: &Regex| pattern.is_match(&text);
        let pixels = self
            .resolution
            .captures(&text)
            .and_then(|captures| captures[1].parse::<i32>().ok())
            .unwrap_or(if has(&self.uhd) { 2160 } else { 0 });
        let quality = if has(&self.cam) {
            StreamReleaseQuality::Cam
        } else if has(&self.remux) {
            StreamReleaseQuality::Remux
        } else if has(&self.bluray) {
            StreamReleaseQuality::Bluray
        } else if has(&self.web_rip) {
            StreamReleaseQuality::Webrip
        } else if has(&self.web_dl) {
            StreamReleaseQuality::WebDl
        } else if has(&self.hdtv) {
            StreamReleaseQuality::Hdtv
        } else if has(&self.dvd) {
            StreamReleaseQuality::Dvd
        } else if has(&self.web) {
            StreamReleaseQuality::WebDl
        } else {
            StreamReleaseQuality::Unknown
        };
        let has_dv = has(&self.dv);
        let has_hdr = has(&self.hdr);
        let mut visual = BTreeSet::new();
        if has_dv {
            visual.insert(if has_hdr { "HDR_DV" } else { "DV_ONLY" }.to_owned());
            visual.insert("DV".to_owned());
        }
        if has_hdr {
            visual.insert("HDR".to_owned());
        }
        if has(&self.hdr_plus) {
            visual.insert("HDR10_PLUS".to_owned());
        }
        if has(&self.sdr) {
            visual.insert("SDR".to_owned());
        }
        if !has_dv && !has_hdr {
            visual.insert("NO_HDR_LABEL".to_owned());
        }
        let mut audio = BTreeSet::new();
        for (name, pattern) in [
            ("ATMOS", &self.atmos),
            ("TRUEHD", &self.true_hd),
            ("DTS_HD", &self.dts_hd),
            ("DDP", &self.ddp),
            ("AAC", &self.aac),
        ] {
            if has(pattern) {
                audio.insert(name.to_owned());
            }
        }
        let group = self
            .group
            .captures(&text)
            .or_else(|| self.anime_group.captures(&text))
            .map(|captures| captures[1].to_owned())
            .unwrap_or_default();
        let codec = if has(&self.hevc) {
            "HEVC"
        } else if has(&self.av1) {
            "AV1"
        } else if has(&self.avc) {
            "AVC"
        } else {
            "UNKNOWN"
        };
        StreamRankingFacts {
            title: bounded.to_owned(),
            resolution: pixels,
            quality,
            codec: codec.to_owned(),
            visual,
            audio,
            known_languages: None,
            group,
            size_bytes: None,
            published_at: None,
            indexer: String::new(),
            media_type: "movie".into(),
            languages: OnceLock::new(),
        }
    }
}

/// `StreamRankingCandidate`: `indexer_order` is the indexer's priority, lowest first; indexers of
/// equal priority tie.
#[derive(Debug, Clone)]
pub struct StreamRankingCandidate<T> {
    pub value: T,
    pub facts: StreamRankingFacts,
    pub key: String,
    pub reliability: i32,
    pub indexer_order: i32,
}

/// `StreamRankingResult`.
#[derive(Debug, Clone)]
pub struct StreamRankingResult<T> {
    pub candidate: StreamRankingCandidate<T>,
    pub score: i32,
    pub tier: Option<String>,
    pub matches: Vec<String>,
    pub overflow: bool,
}

pub const GIB: f64 = 1_073_741_824.0;

/// `sizeAsShown`: a size in hundredths of a GB, as results show it. Indexers report the same
/// release a few bytes apart, so sizes that look equal are ordered by the next key.
pub fn size_as_shown(bytes: i64) -> i64 {
    // `roundToLong` (`Math.round`): halves round up.
    (bytes as f64 / (GIB / 100.0) + 0.5).floor() as i64
}

fn quality_value(quality: StreamReleaseQuality) -> Option<f64> {
    match quality {
        StreamReleaseQuality::Remux => Some(7.0),
        StreamReleaseQuality::Bluray => Some(6.0),
        StreamReleaseQuality::WebDl => Some(5.0),
        StreamReleaseQuality::Webrip => Some(4.0),
        StreamReleaseQuality::Hdtv => Some(3.0),
        StreamReleaseQuality::Dvd => Some(2.0),
        StreamReleaseQuality::Cam => Some(1.0),
        StreamReleaseQuality::Unknown => None,
    }
}

struct Condition {
    source: StreamRankingCondition,
    regex: Option<UserPattern>,
    values: BTreeSet<String>,
}

impl Condition {
    fn new(source: &StreamRankingCondition) -> Self {
        Self {
            regex: (source.operator == StreamRankingOperator::Matches)
                .then(|| UserPattern::new(&source.value).ok())
                .flatten(),
            values: source
                .value
                .split(',')
                .map(|value| value.trim().to_lowercase())
                .collect(),
            source: source.clone(),
        }
    }

    fn matches(&self, facts: &StreamRankingFacts, now: i64) -> bool {
        use StreamRankingField as F;
        use StreamRankingOperator as O;
        if matches!(self.source.field, F::SizeGb | F::AgeDays | F::Resolution) {
            let numeric = match self.source.field {
                F::Resolution => Some(f64::from(facts.resolution)),
                F::SizeGb => facts.size_bytes.map(|bytes| bytes as f64 / GIB),
                F::AgeDays => facts
                    .published_at
                    .map(|at| (now - at).max(0) as f64 / 86_400_000.0),
                _ => None,
            };
            let Some(numeric) = numeric else {
                return false;
            };
            let requested = super::profile::kotlin_to_double(&self.source.value).unwrap_or(f64::NAN);
            return match self.source.operator {
                O::Is => numeric == requested,
                O::IsNot => numeric != requested,
                O::AtLeast => numeric >= requested,
                O::AtMost => numeric <= requested,
                _ => false,
            };
        }
        let actual: Vec<String> = match self.source.field {
            F::Title => vec![facts.title.clone()],
            F::Group => Some(facts.group.clone())
                .filter(|group| !group.is_empty())
                .into_iter()
                .collect(),
            F::Quality => vec![facts.quality.name().to_owned()],
            F::Codec => vec![facts.codec.clone()],
            F::Visual => facts.visual.iter().cloned().collect(),
            F::Audio => facts.audio.iter().cloned().collect(),
            F::Language => facts.languages().to_vec(),
            F::Indexer => Some(facts.indexer.clone())
                .filter(|indexer| !indexer.is_empty())
                .into_iter()
                .collect(),
            F::MediaType => vec![facts.media_type.clone()],
            _ => Vec::new(),
        };
        if actual.is_empty() {
            return false;
        }
        match self.source.operator {
            O::Is => actual
                .iter()
                .any(|value| self.values.contains(&value.to_lowercase())),
            O::IsNot => !actual
                .iter()
                .any(|value| self.values.contains(&value.to_lowercase())),
            O::Contains => {
                let needle = self.source.value.to_lowercase();
                actual.iter().any(|value| value.to_lowercase().contains(&needle))
            }
            O::Matches => self
                .regex
                .as_ref()
                .is_some_and(|regex| actual.iter().any(|value| regex.contains_match_in(value))),
            _ => false,
        }
    }
}

struct Rule {
    source: StreamRankingRule,
    conditions: Vec<Condition>,
}

impl Rule {
    fn matches(&self, facts: &StreamRankingFacts, now: i64) -> bool {
        if self.source.match_any {
            self.conditions
                .iter()
                .any(|condition| condition.matches(facts, now))
        } else {
            self.conditions
                .iter()
                .all(|condition| condition.matches(facts, now))
        }
    }
}

/// Kotlin's `String.compareTo(other, ignoreCase = true)`.
pub(crate) fn compare_ignore_case(left: &str, right: &str) -> std::cmp::Ordering {
    let mut a = left.chars();
    let mut b = right.chars();
    loop {
        match (a.next(), b.next()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x == y => continue,
            (Some(x), Some(y)) => {
                let (ux, uy) = (upper_char(x), upper_char(y));
                if ux != uy {
                    let (lx, ly) = (lower_char(ux), lower_char(uy));
                    if lx != ly {
                        return lx.cmp(&ly);
                    }
                }
            }
        }
    }
}

fn upper_char(c: char) -> char {
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(single), None) => single,
        _ => c,
    }
}

fn lower_char(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(single), None) => single,
        _ => c,
    }
}

/// The values each sort key compares; `None` is missing metadata, which stays last.
type SortKeys = HashMap<StreamRankingKey, Option<f64>>;

/// `StreamRankingEngine`: compiled once per settings snapshot.
pub struct StreamRankingEngine {
    pub profile: StreamRankingProfile,
    scoring: Vec<Rule>,
    filtering: Vec<Rule>,
}

impl StreamRankingEngine {
    pub fn new(profile: StreamRankingProfile) -> Result<Self, String> {
        profile.validate()?;
        let rules: Vec<Rule> = profile
            .rules
            .iter()
            .filter(|rule| rule.enabled)
            .map(|rule| Rule {
                conditions: rule.conditions.iter().map(Condition::new).collect(),
                source: rule.clone(),
            })
            .collect();
        let (scoring, filtering) = rules
            .into_iter()
            .partition(|rule| rule.source.action == StreamRankingAction::Boost);
        Ok(Self {
            profile,
            scoring,
            filtering,
        })
    }

    pub fn rank<T: Clone>(
        &self,
        candidates: Vec<StreamRankingCandidate<T>>,
        now: i64,
    ) -> Vec<StreamRankingResult<T>> {
        let mut accepted = candidates;
        for rule in &self.filtering {
            let require = rule.source.action == StreamRankingAction::Require;
            let filtered: Vec<StreamRankingCandidate<T>> = accepted
                .iter()
                .filter(|candidate| rule.matches(&candidate.facts, now) == require)
                .cloned()
                .collect();
            if rule.source.minimum_remaining == 0
                || filtered
                    .iter()
                    .filter(|candidate| candidate.reliability < 2)
                    .count() as i32
                    >= rule.source.minimum_remaining
            {
                accepted = filtered;
            }
        }
        let profile = &self.profile;
        let mut ranked: Vec<(StreamRankingResult<T>, SortKeys)> = accepted
            .into_iter()
            .map(|candidate| {
                let facts = &candidate.facts;
                let matching: Vec<&Rule> = self
                    .scoring
                    .iter()
                    .filter(|rule| rule.matches(facts, now))
                    .collect();
                let score: i32 = matching.iter().map(|rule| rule.source.score).sum();
                let tier = profile.tier_of(facts);
                let language = profile
                    .preferred_languages
                    .iter()
                    .position(|language| facts.languages().contains(language))
                    .map_or(-1, |index| index as i32);
                let preferred_size = if facts.media_type == "series" {
                    profile.preferred_episode_size_gb
                } else {
                    profile.preferred_movie_size_gb
                };
                let tiers = profile.tiers.len() as i32;
                let languages = profile.preferred_languages.len() as i32;
                let keys = HashMap::from([
                    (
                        StreamRankingKey::Tier,
                        Some(f64::from(if tier < 0 { 0 } else { tiers - tier })),
                    ),
                    (StreamRankingKey::Score, Some(f64::from(score))),
                    (
                        StreamRankingKey::Language,
                        Some(f64::from(if language < 0 { 0 } else { languages - language })),
                    ),
                    (
                        StreamRankingKey::SizePreference,
                        Some(
                            if preferred_size > 0.0
                                && facts
                                    .size_bytes
                                    .is_some_and(|size| size as f64 > preferred_size * GIB)
                            {
                                0.0
                            } else {
                                1.0
                            },
                        ),
                    ),
                    (
                        StreamRankingKey::Resolution,
                        (facts.resolution > 0).then(|| f64::from(facts.resolution)),
                    ),
                    (StreamRankingKey::Quality, quality_value(facts.quality)),
                    (
                        StreamRankingKey::Size,
                        facts.size_bytes.map(|size| size_as_shown(size) as f64),
                    ),
                    (StreamRankingKey::Age, facts.published_at.map(|at| at as f64)),
                    (
                        StreamRankingKey::Indexer,
                        Some(-f64::from(candidate.indexer_order)),
                    ),
                ]);
                let tier_name = usize::try_from(tier)
                    .ok()
                    .and_then(|index| profile.tiers.get(index))
                    .map(|tier| tier.name.clone());
                let matches = matching.iter().map(|rule| rule.source.name.clone()).collect();
                (
                    StreamRankingResult {
                        candidate,
                        score,
                        tier: tier_name,
                        matches,
                        overflow: false,
                    },
                    keys,
                )
            })
            .collect();
        ranked.sort_by(|(left, left_keys), (right, right_keys)| {
            let mut compared = left.candidate.reliability.cmp(&right.candidate.reliability);
            for sort in &profile.sort {
                if compared.is_ne() {
                    break;
                }
                let a = left_keys.get(&sort.key).copied().flatten();
                let b = right_keys.get(&sort.key).copied().flatten();
                // Missing metadata stays last in both directions, without pretending unknown means zero.
                compared = match (a, b) {
                    (None, None) => std::cmp::Ordering::Equal,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (Some(a), Some(b)) => {
                        let ordering = a.total_cmp(&b);
                        if sort.descending {
                            ordering.reverse()
                        } else {
                            ordering
                        }
                    }
                };
            }
            if compared.is_eq() {
                compared = compare_ignore_case(&left.candidate.facts.title, &right.candidate.facts.title);
            }
            if compared.is_eq() {
                compared = left.candidate.key.cmp(&right.candidate.key);
            }
            compared
        });
        let ranked: Vec<StreamRankingResult<T>> = ranked.into_iter().map(|(result, _)| result).collect();
        if profile.top_per_bucket == 0 {
            return ranked;
        }
        let mut counts: HashMap<(i32, i32, StreamReleaseQuality), i32> = HashMap::new();
        let mut leaders = Vec::new();
        let mut overflow = Vec::new();
        for result in ranked {
            let key = (
                result.candidate.reliability,
                result.candidate.facts.resolution,
                result.candidate.facts.quality,
            );
            let count = counts.entry(key).or_insert(0);
            if *count < profile.top_per_bucket {
                leaders.push(result);
            } else {
                overflow.push(StreamRankingResult {
                    overflow: true,
                    ..result
                });
            }
            *count += 1;
        }
        // Reliability is authoritative even when adding variety; known dead releases cannot jump
        // the queue.
        leaders.extend(overflow);
        leaders.sort_by_key(|result| result.candidate.reliability);
        leaders
    }
}

/// `StreamRankingEngines`: a small process cache of compiled profiles, most recent last.
pub fn engine_for(profile: &StreamRankingProfile) -> Result<std::sync::Arc<StreamRankingEngine>, String> {
    static ENGINES: Mutex<Vec<(StreamRankingProfile, std::sync::Arc<StreamRankingEngine>)>> =
        Mutex::new(Vec::new());
    let mut engines = ENGINES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let engine = match engines.iter().position(|(known, _)| known == profile) {
        Some(index) => engines.remove(index).1,
        None => std::sync::Arc::new(StreamRankingEngine::new(profile.clone())?),
    };
    engines.push((profile.clone(), engine.clone()));
    if engines.len() > 8 {
        engines.remove(0);
    }
    Ok(engine)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usenet::ranking::profile::{
        StreamRankingPreset, StreamRankingSort, StreamRankingTier, presets,
    };

    #[test]
    fn facts_read_the_title_once() {
        let facts = StreamRankingFacts::parse(
            "Movie.2024.2160p.UHD.BluRay.REMUX.DV.HDR.HEVC.TrueHD.Atmos.7.1-GRP.mkv",
        );
        assert_eq!(facts.resolution, 2160);
        assert_eq!(facts.quality, StreamReleaseQuality::Remux);
        assert_eq!(facts.codec, "HEVC");
        assert!(
            facts.visual.contains("HDR_DV") && facts.visual.contains("DV") && facts.visual.contains("HDR")
        );
        assert!(facts.audio.contains("ATMOS") && facts.audio.contains("TRUEHD"));
        assert_eq!(facts.group, "GRP");
        let web = StreamRankingFacts::parse("Show.S01E02.1080p.WEB.H264-GRP2");
        assert_eq!(web.quality, StreamReleaseQuality::WebDl);
        assert_eq!(web.codec, "AVC");
        assert!(web.visual.contains("NO_HDR_LABEL"));
        assert_eq!(
            StreamRankingFacts::parse("[SubGroup] Anime - 01 [1080p]").group,
            "SubGroup"
        );
        assert_eq!(
            StreamRankingFacts::languages_of("Movie.2024.MULTi.GERMAN.1080p"),
            ["de", "multi"]
        );
    }

    fn candidate(title: &str, size: i64, reliability: i32) -> StreamRankingCandidate<String> {
        let facts = StreamRankingFacts::parse(title).with_search_facts(None, Some(size), None, "", "movie");
        StreamRankingCandidate {
            value: title.to_owned(),
            facts,
            key: title.to_owned(),
            reliability,
            indexer_order: 1,
        }
    }

    #[test]
    fn reliability_leads_then_the_profile_keys() {
        let profile = StreamRankingProfile {
            tiers: vec![StreamRankingTier {
                name: "4K".into(),
                resolutions: vec![2160],
                qualities: vec![],
            }],
            sort: vec![
                StreamRankingSort::new(StreamRankingKey::Tier),
                StreamRankingSort::new(StreamRankingKey::Size),
            ],
            top_per_bucket: 0,
            ..Default::default()
        };
        let engine = StreamRankingEngine::new(profile).unwrap();
        let ranked = engine.rank(
            vec![
                candidate("A.1080p.WEB-DL-X", 5 * GIB as i64, 1),
                candidate("B.2160p.WEB-DL-X", 10 * GIB as i64, 1),
                candidate("C.2160p.WEB-DL-X", 20 * GIB as i64, 2),
            ],
            0,
        );
        let order: Vec<&str> = ranked
            .iter()
            .map(|result| result.candidate.value.as_str())
            .collect();
        assert_eq!(
            order,
            ["B.2160p.WEB-DL-X", "A.1080p.WEB-DL-X", "C.2160p.WEB-DL-X"]
        );
        assert_eq!(ranked[0].tier.as_deref(), Some("4K"));
    }

    #[test]
    fn filters_keep_alternatives_when_asked_to() {
        let mut profile = presets::profile(StreamRankingPreset::Balanced);
        profile.top_per_bucket = 0;
        let engine = StreamRankingEngine::new(profile).unwrap();
        // Only one candidate avoids the compressed group: the five-left filter keeps them all.
        let ranked = engine.rank(
            vec![
                candidate("Movie.2020.1080p.WEB-DL-YTS", GIB as i64, 1),
                candidate("Movie.2020.1080p.WEB-DL-FLUX", GIB as i64, 1),
            ],
            0,
        );
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].candidate.value, "Movie.2020.1080p.WEB-DL-FLUX");
        assert!(
            ranked[0]
                .matches
                .iter()
                .any(|name| name == "WEB • leading groups")
        );
    }

    #[test]
    fn sizes_are_compared_as_shown() {
        assert_eq!(size_as_shown(GIB as i64), 100);
        assert_eq!(size_as_shown(GIB as i64 + 1000), 100);
        assert_eq!(compare_ignore_case("abc", "ABD"), std::cmp::Ordering::Less);
        assert_eq!(compare_ignore_case("ABC", "abc"), std::cmp::Ordering::Equal);
    }
}
