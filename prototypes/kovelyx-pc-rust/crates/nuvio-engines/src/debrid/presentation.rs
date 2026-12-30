//! `DebridStreamPresentation`, `DebridStreamMetadata` and `DebridStreamFormatter`: which Debrid
//! results a stream list shows, in what order, and with what name and description.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use nuvio_core::streams::{
    StreamClientResolve, StreamClientResolveParsed, StreamDebridCacheState, StreamItem,
};
use regex::Regex;

use super::models::DebridProviderCapability;
use super::settings::{
    DebridSettings, DebridStreamAudioChannel, DebridStreamAudioTag, DebridStreamCodecFilter,
    DebridStreamEncode, DebridStreamFeatureFilter, DebridStreamLanguage, DebridStreamMinimumQuality,
    DebridStreamPreferences, DebridStreamQuality, DebridStreamResolution, DebridStreamSortCriterion,
    DebridStreamSortDirection, DebridStreamSortKey, DebridStreamSortMode, DebridStreamVisualTag,
    provider_by_id, provider_display_name, provider_short_name,
};
use super::template::{TemplateValue, TemplateValues, render};

// ---- DebridStreamPresentation ---------------------------------------------------------------

/// `DebridStreamPresentation.apply` for one addon's streams.
pub fn apply(streams: Vec<StreamItem>, settings: &DebridSettings) -> Vec<StreamItem> {
    if !settings.can_resolve_playable_links() {
        return streams;
    }
    let visible: Vec<StreamItem> = streams
        .into_iter()
        .filter(|stream| !is_inactive_resolver_stream(stream, settings))
        .filter(|stream| !is_uncached_debrid_stream(stream))
        .collect();
    let (debrid, passthrough): (Vec<StreamItem>, Vec<StreamItem>) =
        visible.into_iter().partition(is_managed_debrid_stream);
    if debrid.is_empty() {
        return passthrough;
    }
    let should_format =
        settings.has_custom_stream_formatting() || debrid.iter().any(|stream| !stream.badges.is_empty());
    let mut presented: Vec<StreamItem> = apply_preferences_with_facts(debrid, settings)
        .into_iter()
        .map(|(stream, facts)| {
            if should_format {
                format_with_facts(&stream, settings, Some(&facts))
            } else {
                stream
            }
        })
        .collect();
    presented.extend(passthrough);
    presented
}

/// `applyPreferences`.
pub fn apply_preferences(streams: Vec<StreamItem>, settings: &DebridSettings) -> Vec<StreamItem> {
    apply_preferences_with_facts(streams, settings)
        .into_iter()
        .map(|(stream, _)| stream)
        .collect()
}

/// `applyPreferencesWithFacts`: filters, the stable sort of the criteria, then the limits.
pub fn apply_preferences_with_facts(
    streams: Vec<StreamItem>,
    settings: &DebridSettings,
) -> Vec<(StreamItem, DebridStreamFacts)> {
    let preferences = effective_preferences(settings);
    let mut matched: Vec<(StreamItem, DebridStreamFacts)> = streams
        .into_iter()
        .map(|stream| {
            let facts = facts(&stream, &preferences);
            (stream, facts)
        })
        .filter(|(_, facts)| facts.matches_filters(&preferences))
        .collect();
    if !preferences.sort_criteria.is_empty() {
        matched.sort_by(|left, right| compare_facts(&left.1, &right.1, &preferences.sort_criteria));
    }
    apply_limits(matched, &preferences)
}

/// `isManagedDebridStream`.
pub fn is_managed_debrid_stream(stream: &StreamItem) -> bool {
    let status = stream.debrid_cache_status.as_ref();
    stream.is_addon_debrid_candidate()
        && (stream.is_direct_debrid_stream()
            || (stream.is_torrent()
                && status.is_some_and(|status| {
                    provider_by_id(&status.provider_id).is_some_and(|provider| {
                        provider.supports(DebridProviderCapability::LocalTorrentCacheCheck)
                    }) && status.state != StreamDebridCacheState::Checking
                })))
}

fn is_uncached_debrid_stream(stream: &StreamItem) -> bool {
    stream.is_installed_addon_stream()
        && stream.debrid_cache_status.as_ref().is_some_and(|status| {
            provider_by_id(&status.provider_id)
                .is_some_and(|provider| provider.supports(DebridProviderCapability::LocalTorrentCacheCheck))
                && status.state == StreamDebridCacheState::NotCached
        })
}

fn is_inactive_resolver_stream(stream: &StreamItem, settings: &DebridSettings) -> bool {
    let Some(stream_provider) = stream
        .client_resolve
        .as_ref()
        .and_then(|resolve| resolve.service.as_deref())
        .and_then(provider_by_id)
    else {
        return false;
    };
    let Some(active) = settings.active_resolver_provider_id() else {
        return false;
    };
    stream.is_direct_debrid_stream() && stream_provider.id != active
}

fn apply_limits(
    streams: Vec<(StreamItem, DebridStreamFacts)>,
    preferences: &DebridStreamPreferences,
) -> Vec<(StreamItem, DebridStreamFacts)> {
    let mut resolution_counts: HashMap<DebridStreamResolution, i32> = HashMap::new();
    let mut quality_counts: HashMap<DebridStreamQuality, i32> = HashMap::new();
    let mut result = Vec::new();
    for entry in streams {
        if preferences.max_results > 0 && result.len() as i32 >= preferences.max_results {
            break;
        }
        let resolution = entry.1.resolution;
        let quality = entry.1.quality;
        if preferences.max_per_resolution > 0
            && *resolution_counts.get(&resolution).unwrap_or(&0) >= preferences.max_per_resolution
        {
            continue;
        }
        if preferences.max_per_quality > 0
            && *quality_counts.get(&quality).unwrap_or(&0) >= preferences.max_per_quality
        {
            continue;
        }
        *resolution_counts.entry(resolution).or_insert(0) += 1;
        *quality_counts.entry(quality).or_insert(0) += 1;
        result.push(entry);
    }
    result
}

fn gigabytes(value: i32) -> i64 {
    i64::from(value) * 1_000_000_000
}

fn compare_facts(
    left: &DebridStreamFacts,
    right: &DebridStreamFacts,
    criteria: &[DebridStreamSortCriterion],
) -> Ordering {
    for criterion in criteria {
        let comparison = compare_key(left, right, *criterion);
        if comparison != Ordering::Equal {
            return comparison;
        }
    }
    Ordering::Equal
}

fn compare_key(
    left: &DebridStreamFacts,
    right: &DebridStreamFacts,
    criterion: DebridStreamSortCriterion,
) -> Ordering {
    // `compareTo(...) * -direction`: DESC (-1) keeps ranks ascending (best first).
    let ranked = |ordering: Ordering| {
        if criterion.direction == DebridStreamSortDirection::Asc {
            ordering.reverse()
        } else {
            ordering
        }
    };
    match criterion.key {
        DebridStreamSortKey::Resolution => ranked(left.resolution_rank.cmp(&right.resolution_rank)),
        DebridStreamSortKey::Quality => ranked(left.quality_rank.cmp(&right.quality_rank)),
        DebridStreamSortKey::VisualTag => ranked(left.visual_rank.cmp(&right.visual_rank)),
        DebridStreamSortKey::AudioTag => ranked(left.audio_rank.cmp(&right.audio_rank)),
        DebridStreamSortKey::AudioChannel => ranked(left.channel_rank.cmp(&right.channel_rank)),
        DebridStreamSortKey::Encode => ranked(left.encode_rank.cmp(&right.encode_rank)),
        DebridStreamSortKey::Size => {
            let ordering = left.size.unwrap_or(0).cmp(&right.size.unwrap_or(0));
            if criterion.direction == DebridStreamSortDirection::Asc {
                ordering
            } else {
                ordering.reverse()
            }
        }
        DebridStreamSortKey::Language => ranked(left.language_rank.cmp(&right.language_rank)),
        DebridStreamSortKey::ReleaseGroup => left
            .release_group
            .to_lowercase()
            .cmp(&right.release_group.to_lowercase()),
    }
}

// ---- DebridStreamMetadata -------------------------------------------------------------------

/// `DebridStreamFacts`.
#[derive(Debug, Clone, PartialEq)]
pub struct DebridStreamFacts {
    pub resolution: DebridStreamResolution,
    pub quality: DebridStreamQuality,
    pub visual_tags: Vec<DebridStreamVisualTag>,
    pub audio_tags: Vec<DebridStreamAudioTag>,
    pub audio_channels: Vec<DebridStreamAudioChannel>,
    pub encode: DebridStreamEncode,
    pub languages: Vec<DebridStreamLanguage>,
    pub release_group: String,
    pub size: Option<i64>,
    pub resolution_rank: usize,
    pub quality_rank: usize,
    pub visual_rank: usize,
    pub audio_rank: usize,
    pub channel_rank: usize,
    pub encode_rank: usize,
    pub language_rank: usize,
}

impl DebridStreamFacts {
    /// `matchesFilters`.
    fn matches_filters(&self, preferences: &DebridStreamPreferences) -> bool {
        let p = preferences;
        if !p.required_resolutions.is_empty() && !p.required_resolutions.contains(&self.resolution) {
            return false;
        }
        if p.excluded_resolutions.contains(&self.resolution) {
            return false;
        }
        if !p.required_qualities.is_empty() && !p.required_qualities.contains(&self.quality) {
            return false;
        }
        if p.excluded_qualities.contains(&self.quality) {
            return false;
        }
        if !p.required_visual_tags.is_empty()
            && !self
                .visual_tags
                .iter()
                .any(|tag| p.required_visual_tags.contains(tag))
        {
            return false;
        }
        if self
            .visual_tags
            .iter()
            .any(|tag| p.excluded_visual_tags.contains(tag))
        {
            return false;
        }
        if !p.required_audio_tags.is_empty()
            && !self
                .audio_tags
                .iter()
                .any(|tag| p.required_audio_tags.contains(tag))
        {
            return false;
        }
        if self
            .audio_tags
            .iter()
            .any(|tag| p.excluded_audio_tags.contains(tag))
        {
            return false;
        }
        if !p.required_audio_channels.is_empty()
            && !self
                .audio_channels
                .iter()
                .any(|channel| p.required_audio_channels.contains(channel))
        {
            return false;
        }
        if self
            .audio_channels
            .iter()
            .any(|channel| p.excluded_audio_channels.contains(channel))
        {
            return false;
        }
        if !p.required_encodes.is_empty() && !p.required_encodes.contains(&self.encode) {
            return false;
        }
        if p.excluded_encodes.contains(&self.encode) {
            return false;
        }
        if !p.required_languages.is_empty()
            && !self
                .languages
                .iter()
                .any(|language| p.required_languages.contains(language))
        {
            return false;
        }
        if !self.languages.is_empty()
            && self
                .languages
                .iter()
                .all(|language| p.excluded_languages.contains(language))
        {
            return false;
        }
        let group = self.release_group.to_lowercase();
        if !p.required_release_groups.is_empty()
            && !p
                .required_release_groups
                .iter()
                .any(|required| required.to_lowercase() == group)
        {
            return false;
        }
        if p.excluded_release_groups
            .iter()
            .any(|excluded| excluded.to_lowercase() == group)
        {
            return false;
        }
        if p.size_min_gb > 0 && self.size.is_some_and(|size| size < gigabytes(p.size_min_gb)) {
            return false;
        }
        if p.size_max_gb > 0 && self.size.is_some_and(|size| size > gigabytes(p.size_max_gb)) {
            return false;
        }
        true
    }
}

/// `effectivePreferences`: the stored preferences, else the legacy settings mapped onto them.
pub fn effective_preferences(settings: &DebridSettings) -> DebridStreamPreferences {
    let default = DebridStreamPreferences::default();
    if settings.stream_preferences != default {
        return settings.stream_preferences.normalized();
    }
    if settings.stream_max_results == 0
        && settings.stream_sort_mode == DebridStreamSortMode::Default
        && settings.stream_minimum_quality == DebridStreamMinimumQuality::Any
        && settings.stream_dolby_vision_filter == DebridStreamFeatureFilter::Any
        && settings.stream_hdr_filter == DebridStreamFeatureFilter::Any
        && settings.stream_codec_filter == DebridStreamCodecFilter::Any
    {
        return default;
    }
    use DebridStreamSortDirection::{Asc, Desc};
    use DebridStreamVisualTag::*;
    let mut preferences = DebridStreamPreferences {
        max_results: settings.stream_max_results,
        sort_criteria: match settings.stream_sort_mode {
            DebridStreamSortMode::Default => default.sort_criteria.clone(),
            DebridStreamSortMode::QualityDesc => vec![
                DebridStreamSortCriterion::new(DebridStreamSortKey::Resolution, Desc),
                DebridStreamSortCriterion::new(DebridStreamSortKey::Quality, Desc),
                DebridStreamSortCriterion::new(DebridStreamSortKey::Size, Desc),
            ],
            DebridStreamSortMode::SizeDesc => {
                vec![DebridStreamSortCriterion::new(DebridStreamSortKey::Size, Desc)]
            }
            DebridStreamSortMode::SizeAsc => {
                vec![DebridStreamSortCriterion::new(DebridStreamSortKey::Size, Asc)]
            }
        },
        required_resolutions: DebridStreamResolution::default_order()
            .into_iter()
            .filter(|resolution| {
                resolution.value() >= settings.stream_minimum_quality.min_resolution()
                    && *resolution != DebridStreamResolution::Unknown
            })
            .collect(),
        ..default
    };
    let dolby_vision = [Dv, DvOnly, HdrDv];
    let hdr = [Hdr, Hdr10, Hdr10Plus, Hlg, HdrOnly, HdrDv];
    match settings.stream_dolby_vision_filter {
        DebridStreamFeatureFilter::Any => {}
        DebridStreamFeatureFilter::Exclude => preferences.excluded_visual_tags.extend(dolby_vision),
        DebridStreamFeatureFilter::Only => preferences.required_visual_tags.extend(dolby_vision),
    }
    match settings.stream_hdr_filter {
        DebridStreamFeatureFilter::Any => {}
        DebridStreamFeatureFilter::Exclude => preferences.excluded_visual_tags.extend(hdr),
        DebridStreamFeatureFilter::Only => preferences.required_visual_tags.extend(hdr),
    }
    match settings.stream_codec_filter {
        DebridStreamCodecFilter::Any => {}
        DebridStreamCodecFilter::H264 => preferences.required_encodes = vec![DebridStreamEncode::Avc],
        DebridStreamCodecFilter::Hevc => preferences.required_encodes = vec![DebridStreamEncode::Hevc],
        DebridStreamCodecFilter::Av1 => preferences.required_encodes = vec![DebridStreamEncode::Av1],
    }
    preferences.normalized()
}

fn token_regex(pattern: &str) -> Regex {
    Regex::new(&format!("(^|[^a-z0-9])({pattern})([^a-z0-9]|$)")).expect("token regex")
}

struct MetadataRegexes {
    dolby_vision: Regex,
    hdr: Regex,
    release_group: Regex,
    non_alphanumeric: Regex,
    non_alphanumeric_or_plus: Regex,
    non_alphanumeric_run: Regex,
    resolutions: Vec<(Regex, DebridStreamResolution)>,
    languages: Vec<(DebridStreamLanguage, Regex)>,
}

/// Words release names use for each language besides its code. Short words that are common in
/// titles ("por", "chi", "fra") are left out so a title is not read as a language.
fn language_aliases(language: DebridStreamLanguage) -> &'static [&'static str] {
    use DebridStreamLanguage::*;
    match language {
        En => &["eng", "english"],
        Hi => &["hin", "hindi"],
        It => &["ita", "italian", "italiano"],
        Es => &["spa", "esp", "spanish", "espanol", "castellano"],
        Fr => &["fre", "french", "truefrench"],
        De => &["ger", "deu", "german", "deutsch"],
        Pt => &["portuguese", "portugues"],
        Pl => &["pol", "polish"],
        Cs => &["cze", "czech"],
        La => &["latino"],
        Ja => &["jpn", "japanese"],
        Ko => &["kor", "korean"],
        Zh => &["chinese"],
        Multi | Unknown => &[],
    }
}

fn regexes() -> &'static MetadataRegexes {
    static REGEXES: OnceLock<MetadataRegexes> = OnceLock::new();
    REGEXES.get_or_init(|| MetadataRegexes {
        dolby_vision: token_regex("dv|dovi|dolby[ ._-]?vision"),
        hdr: token_regex(r"hdr|hdr10|hdr10plus|hdr10\+|hlg"),
        release_group: Regex::new(r"(?i)-([a-z0-9][a-z0-9._]{1,24})($|\.)").expect("release group regex"),
        non_alphanumeric: Regex::new("[^a-z0-9]").expect("regex"),
        non_alphanumeric_or_plus: Regex::new("[^a-z0-9+]").expect("regex"),
        non_alphanumeric_run: Regex::new("[^a-z0-9]+").expect("regex"),
        resolutions: vec![
            (token_regex("2160p?|4k|uhd"), DebridStreamResolution::P2160),
            (token_regex("1440p?|2k"), DebridStreamResolution::P1440),
            (token_regex("1080p?|fhd"), DebridStreamResolution::P1080),
            (token_regex("720p?|hd"), DebridStreamResolution::P720),
            (token_regex("576p?"), DebridStreamResolution::P576),
            (token_regex("480p?|sd"), DebridStreamResolution::P480),
            (token_regex("360p?"), DebridStreamResolution::P360),
        ],
        languages: DebridStreamLanguage::ALL
            .iter()
            .map(|language| {
                let tokens: Vec<String> = std::iter::once(language.code())
                    .chain(language_aliases(*language).iter().copied())
                    .map(regex::escape)
                    .collect();
                (*language, token_regex(&tokens.join("|")))
            })
            .collect(),
    })
}

/// `hasToken`: the receiver must already be lowercase.
fn has_token(text: &str, token: &str) -> bool {
    static CACHE: OnceLock<Mutex<HashMap<String, Regex>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let regex = {
        let mut cache = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        cache
            .entry(token.to_owned())
            .or_insert_with(|| {
                Regex::new(&format!(
                    "(^|[^a-z0-9]){}([^a-z0-9]|$)",
                    regex::escape(&token.to_lowercase())
                ))
                .expect("token regex")
            })
            .clone()
    };
    regex.is_match(text)
}

fn parsed(stream: &StreamItem) -> Option<&StreamClientResolveParsed> {
    stream
        .client_resolve
        .as_ref()?
        .stream
        .as_ref()?
        .raw
        .as_ref()?
        .parsed
        .as_ref()
}

/// `DebridStreamMetadata.facts`.
pub fn facts(stream: &StreamItem, preferences: &DebridStreamPreferences) -> DebridStreamFacts {
    let parsed = parsed(stream);
    let search_text = stream_search_text(stream);
    let resolution = [
        parsed.and_then(|p| p.resolution.as_deref()),
        parsed.and_then(|p| p.quality.as_deref()),
        Some(search_text.as_str()),
    ]
    .into_iter()
    .find_map(resolution_value)
    .unwrap_or(DebridStreamResolution::Unknown);
    let quality = stream_quality(parsed.and_then(|p| p.quality.as_deref()), &search_text);
    let visual_tags = stream_visual_tags(parsed.map(|p| p.hdr.as_slice()).unwrap_or_default(), &search_text);
    let audio_tags = stream_audio_tags(
        parsed.map(|p| p.audio.as_slice()).unwrap_or_default(),
        &search_text,
    );
    let audio_channels = stream_audio_channels(
        parsed.map(|p| p.channels.as_slice()).unwrap_or_default(),
        &search_text,
    );
    let encode = stream_encode(parsed.and_then(|p| p.codec.as_deref()), &search_text);
    let mut languages: Vec<DebridStreamLanguage> = parsed
        .map(|p| {
            p.languages
                .iter()
                .filter_map(|value| language_for(value))
                .collect()
        })
        .unwrap_or_default();
    if languages.is_empty() {
        let text = language_search_text(stream);
        languages = regexes()
            .languages
            .iter()
            .filter(|(_, regex)| regex.is_match(&text))
            .map(|(language, _)| *language)
            .collect();
    }
    let release_group = parsed
        .and_then(|p| p.group.clone())
        .filter(|group| !group.trim().is_empty())
        .unwrap_or_else(|| release_group_from_text(&search_text));
    DebridStreamFacts {
        resolution_rank: rank(&resolution, &preferences.preferred_resolutions),
        quality_rank: rank(&quality, &preferences.preferred_qualities),
        visual_rank: rank_any(&visual_tags, &preferences.preferred_visual_tags),
        audio_rank: rank_any(&audio_tags, &preferences.preferred_audio_tags),
        channel_rank: rank_any(&audio_channels, &preferences.preferred_audio_channels),
        encode_rank: rank(&encode, &preferences.preferred_encodes),
        language_rank: languages
            .iter()
            .map(|language| rank(language, &preferences.preferred_languages))
            .min()
            .unwrap_or(usize::MAX),
        resolution,
        quality,
        visual_tags,
        audio_tags,
        audio_channels,
        encode,
        languages,
        release_group,
        size: stream_size(stream),
    }
}

fn resolution_value(value: Option<&str>) -> Option<DebridStreamResolution> {
    let normalized = value.unwrap_or_default().to_lowercase();
    regexes()
        .resolutions
        .iter()
        .find(|(regex, _)| regex.is_match(&normalized))
        .map(|(_, resolution)| *resolution)
}

fn joined_lower(first: Option<&str>, search_text: &str) -> String {
    first
        .into_iter()
        .chain(std::iter::once(search_text))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn stream_quality(parsed_quality: Option<&str>, search_text: &str) -> DebridStreamQuality {
    use DebridStreamQuality::*;
    let text = joined_lower(parsed_quality, search_text);
    if text.contains("remux") {
        BlurayRemux
    } else if text.contains("blu-ray")
        || text.contains("bluray")
        || text.contains("bdrip")
        || text.contains("brrip")
    {
        Bluray
    } else if text.contains("web-dl") || text.contains("webdl") {
        WebDl
    } else if text.contains("webrip") || text.contains("web-rip") {
        Webrip
    } else if text.contains("hdrip") {
        Hdrip
    } else if text.contains("hd-rip") || text.contains("hcrip") {
        HdRip
    } else if text.contains("dvdrip") {
        Dvdrip
    } else if text.contains("hdtv") {
        Hdtv
    } else if has_token(&text, "cam") {
        Cam
    } else if has_token(&text, "ts") {
        Ts
    } else if has_token(&text, "tc") {
        Tc
    } else if has_token(&text, "scr") {
        Scr
    } else {
        Unknown
    }
}

fn list_text(values: &[String], search_text: &str) -> String {
    values
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(search_text))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn distinct_or_unknown<T: PartialEq + Copy>(tags: Vec<T>, unknown: T) -> Vec<T> {
    let mut result: Vec<T> = Vec::new();
    for tag in tags {
        if !result.contains(&tag) {
            result.push(tag);
        }
    }
    if result.is_empty() { vec![unknown] } else { result }
}

fn is_dolby_vision_token(value: &str) -> bool {
    let normalized = regexes()
        .non_alphanumeric
        .replace_all(&value.to_lowercase(), "")
        .into_owned();
    matches!(normalized.as_str(), "dv" | "dovi" | "dolbyvision")
}

fn is_hdr_token(value: &str) -> bool {
    let normalized = regexes()
        .non_alphanumeric_or_plus
        .replace_all(&value.to_lowercase(), "")
        .into_owned();
    matches!(
        normalized.as_str(),
        "hdr" | "hdr10" | "hdr10+" | "hdr10plus" | "hlg"
    )
}

fn stream_visual_tags(parsed_hdr: &[String], search_text: &str) -> Vec<DebridStreamVisualTag> {
    use DebridStreamVisualTag::*;
    let text = list_text(parsed_hdr, search_text);
    let has_dv = parsed_hdr.iter().any(|value| is_dolby_vision_token(value))
        || regexes().dolby_vision.is_match(search_text);
    let has_hdr = parsed_hdr.iter().any(|value| is_hdr_token(value)) || regexes().hdr.is_match(search_text);
    let mut tags = Vec::new();
    if has_dv && has_hdr {
        tags.push(HdrDv);
    }
    if has_dv && !has_hdr {
        tags.push(DvOnly);
    }
    if has_hdr && !has_dv {
        tags.push(HdrOnly);
    }
    if text.contains("hdr10+") || text.contains("hdr10plus") {
        tags.push(Hdr10Plus);
    }
    if text.contains("hdr10") {
        tags.push(Hdr10);
    }
    if has_dv {
        tags.push(Dv);
    }
    if has_hdr {
        tags.push(Hdr);
    }
    if has_token(&text, "hlg") {
        tags.push(Hlg);
    }
    if text.contains("10bit") || text.contains("10 bit") {
        tags.push(TenBit);
    }
    if has_token(&text, "3d") {
        tags.push(ThreeD);
    }
    if has_token(&text, "imax") {
        tags.push(Imax);
    }
    if has_token(&text, "ai") {
        tags.push(Ai);
    }
    if has_token(&text, "sdr") {
        tags.push(Sdr);
    }
    if text.contains("h-ou") {
        tags.push(HOu);
    }
    if text.contains("h-sbs") {
        tags.push(HSbs);
    }
    distinct_or_unknown(tags, Unknown)
}

fn stream_audio_tags(parsed_audio: &[String], search_text: &str) -> Vec<DebridStreamAudioTag> {
    use DebridStreamAudioTag::*;
    let text = list_text(parsed_audio, search_text);
    let mut tags = Vec::new();
    if has_token(&text, "atmos") {
        tags.push(Atmos);
    }
    if text.contains("dd+") || text.contains("ddp") || text.contains("dolby digital plus") {
        tags.push(DdPlus);
    }
    if has_token(&text, "dd") || text.contains("ac3") || text.contains("dolby digital") {
        tags.push(Dd);
    }
    if text.contains("dts:x") || text.contains("dtsx") {
        tags.push(DtsX);
    }
    if text.contains("dts-hd ma") || text.contains("dtshd ma") {
        tags.push(DtsHdMa);
    }
    if text.contains("dts-hd") || text.contains("dtshd") {
        tags.push(DtsHd);
    }
    if text.contains("dts-es") || text.contains("dtses") {
        tags.push(DtsEs);
    }
    if has_token(&text, "dts") {
        tags.push(Dts);
    }
    if text.contains("truehd") || text.contains("true hd") {
        tags.push(Truehd);
    }
    if has_token(&text, "opus") {
        tags.push(Opus);
    }
    if has_token(&text, "flac") {
        tags.push(Flac);
    }
    if has_token(&text, "aac") {
        tags.push(Aac);
    }
    distinct_or_unknown(tags, Unknown)
}

fn stream_audio_channels(parsed_channels: &[String], search_text: &str) -> Vec<DebridStreamAudioChannel> {
    use DebridStreamAudioChannel::*;
    let text = list_text(parsed_channels, search_text);
    let mut channels = Vec::new();
    if has_token(&text, "7.1") {
        channels.push(Ch7_1);
    }
    if has_token(&text, "6.1") {
        channels.push(Ch6_1);
    }
    if has_token(&text, "5.1") || has_token(&text, "6ch") {
        channels.push(Ch5_1);
    }
    if has_token(&text, "2.0") {
        channels.push(Ch2_0);
    }
    distinct_or_unknown(channels, Unknown)
}

fn stream_encode(parsed_codec: Option<&str>, search_text: &str) -> DebridStreamEncode {
    use DebridStreamEncode::*;
    let text = joined_lower(parsed_codec, search_text);
    if has_token(&text, "av1") {
        Av1
    } else if has_token(&text, "hevc") || has_token(&text, "h265") || has_token(&text, "x265") {
        Hevc
    } else if has_token(&text, "avc") || has_token(&text, "h264") || has_token(&text, "x264") {
        Avc
    } else if has_token(&text, "xvid") {
        Xvid
    } else if has_token(&text, "divx") {
        Divx
    } else {
        Unknown
    }
}

fn language_for(value: &str) -> Option<DebridStreamLanguage> {
    let normalized = value.trim().to_lowercase();
    DebridStreamLanguage::ALL.iter().copied().find(|language| {
        normalized == language.code()
            || normalized == language.label().to_lowercase()
            || language_aliases(*language).contains(&normalized.as_str())
    })
}

fn release_group_from_text(text: &str) -> String {
    regexes()
        .release_group
        .captures(text)
        .and_then(|captures| captures.get(1))
        .map(|group| group.as_str().to_owned())
        .unwrap_or_default()
}

fn rank<T: PartialEq>(value: &T, preferred: &[T]) -> usize {
    preferred
        .iter()
        .position(|item| item == value)
        .unwrap_or(usize::MAX)
}

fn rank_any<T: PartialEq>(values: &[T], preferred: &[T]) -> usize {
    values
        .iter()
        .map(|value| rank(value, preferred))
        .min()
        .unwrap_or(usize::MAX)
}

fn stream_size(stream: &StreamItem) -> Option<i64> {
    stream
        .client_resolve
        .as_ref()
        .and_then(|resolve| resolve.stream.as_ref())
        .and_then(|inner| inner.raw.as_ref())
        .and_then(|raw| raw.size)
        .or(stream.behavior_hints.video_size)
        .or_else(|| {
            stream
                .debrid_cache_status
                .as_ref()
                .and_then(|status| status.cached_size)
        })
}

fn stream_search_text(stream: &StreamItem) -> String {
    let parsed = parsed(stream);
    let mut texts: Vec<String> = stream_texts(stream);
    if let Some(parsed) = parsed {
        texts.extend(parsed.resolution.clone());
        texts.extend(parsed.quality.clone());
        texts.extend(parsed.codec.clone());
        texts.push(parsed.hdr.join(" "));
        texts.push(parsed.audio.join(" "));
    }
    texts.join(" ").to_lowercase()
}

fn stream_texts(stream: &StreamItem) -> Vec<String> {
    let resolve = stream.client_resolve.as_ref();
    let raw = resolve
        .and_then(|resolve| resolve.stream.as_ref())
        .and_then(|inner| inner.raw.as_ref());
    [
        stream.name.clone(),
        stream.title.clone(),
        stream.description.clone(),
        stream.behavior_hints.filename.clone(),
        stream
            .debrid_cache_status
            .as_ref()
            .and_then(|status| status.cached_name.clone()),
        resolve.and_then(|resolve| resolve.torrent_name.clone()),
        resolve.and_then(|resolve| resolve.filename.clone()),
        raw.and_then(|raw| raw.torrent_name.clone()),
        raw.and_then(|raw| raw.filename.clone()),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// `languageSearchText`: the media title is removed from each text (first match only) before
/// languages are matched, so title words are not read as the stream language.
fn language_search_text(stream: &StreamItem) -> String {
    let resolve = stream.client_resolve.as_ref();
    let mut titles: Vec<Vec<String>> = Vec::new();
    let mut patterns: Vec<String> = Vec::new();
    for title in [
        parsed(stream).and_then(|p| p.parsed_title.as_deref()),
        resolve.and_then(|r| r.title.as_deref()),
    ]
    .into_iter()
    .flatten()
    {
        let words: Vec<String> = regexes()
            .non_alphanumeric_run
            .split(&title.to_lowercase())
            .filter(|word| !word.is_empty())
            .map(str::to_owned)
            .collect();
        if words.is_empty() {
            continue;
        }
        let pattern = words.join("[^a-z0-9]+");
        if !patterns.contains(&pattern) {
            patterns.push(pattern);
            titles.push(words);
        }
    }
    let mut ordered: Vec<(String, Regex)> = patterns
        .into_iter()
        .map(|pattern| {
            let regex = Regex::new(&format!("(^|[^a-z0-9]){pattern}")).expect("title regex");
            (format!("(^|[^a-z0-9]){pattern}(?=[^a-z0-9]|$)"), regex)
        })
        .collect();
    // `sortedByDescending { it.pattern.length }` (stable).
    ordered.sort_by_key(|entry| std::cmp::Reverse(entry.0.len()));
    stream_texts(stream)
        .iter()
        .map(|text| {
            ordered.iter().fold(text.to_lowercase(), |remaining, (_, regex)| {
                replace_first_title(&remaining, regex)
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `replaceFirst` of `(^|[^a-z0-9])title(?=[^a-z0-9]|$)`: the lookahead is checked by hand.
fn replace_first_title(text: &str, regex: &Regex) -> String {
    let mut start = 0;
    while start <= text.len() {
        let Some(found) = regex.find_at(text, start) else {
            break;
        };
        let after = text[found.end()..].chars().next();
        if after.is_none_or(|char| !char.is_ascii_lowercase() && !char.is_ascii_digit()) {
            return format!("{} {}", &text[..found.start()], &text[found.end()..]);
        }
        start = found.start() + text[found.start()..].chars().next().map_or(1, char::len_utf8);
    }
    text.to_owned()
}

// ---- DebridStreamFormatter ------------------------------------------------------------------

/// `DebridStreamFormatter.format`.
pub fn format(stream: &StreamItem, settings: &DebridSettings) -> StreamItem {
    format_with_facts(stream, settings, None)
}

fn format_with_facts(
    stream: &StreamItem,
    settings: &DebridSettings,
    facts: Option<&DebridStreamFacts>,
) -> StreamItem {
    if !is_managed_debrid_stream(stream) {
        return stream.clone();
    }
    let computed;
    let facts = match facts {
        Some(facts) => facts,
        None => {
            computed = self::facts(stream, &effective_preferences(settings));
            &computed
        }
    };
    let (formatted_name, formatted_description) = render_templates(settings, &build_values(stream, facts));
    let mut formatted = stream.clone();
    formatted.name = Some(if formatted_name.trim().is_empty() {
        stream
            .name
            .clone()
            .unwrap_or_else(|| provider_display_name(service_id(stream)))
    } else {
        formatted_name
    });
    formatted.description = if formatted_description.trim().is_empty() {
        stream.description.clone().or_else(|| stream.title.clone())
    } else {
        Some(formatted_description)
    };
    formatted
}

/// `DebridStreamFormatter.render`: the name and description `settings`' templates draw from
/// `values`, keyed like the fields of `build_values`; either is blank when its template renders
/// nothing. Sources with their own fields, such as built-in Usenet results, show them with the same
/// templates.
pub fn render_templates(settings: &DebridSettings, values: &TemplateValues) -> (String, String) {
    static WHITESPACE: OnceLock<Regex> = OnceLock::new();
    let whitespace = WHITESPACE.get_or_init(|| Regex::new(r"\s+").expect("whitespace regex"));
    let name_lines = line_sequence(&render(&settings.stream_name_template, values))
        .into_iter()
        .map(|line| line.trim().to_owned())
        .collect::<Vec<_>>()
        .join(" ");
    let name = whitespace.replace_all(&name_lines, " ").trim().to_owned();
    let description = line_sequence(&render(&settings.stream_description_template, values))
        .into_iter()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned();
    (name, description)
}

/// Kotlin `lineSequence`: `\r\n`, `\n` and `\r` break lines.
fn line_sequence(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\n' => {
                lines.push(&text[start..index]);
                start = index + 1;
            }
            b'\r' => {
                lines.push(&text[start..index]);
                if bytes.get(index + 1) == Some(&b'\n') {
                    index += 1;
                }
                start = index + 1;
            }
            _ => {}
        }
        index += 1;
    }
    lines.push(&text[start..]);
    lines
}

fn service_id(stream: &StreamItem) -> Option<&str> {
    stream
        .debrid_cache_status
        .as_ref()
        .map(|status| status.provider_id.as_str())
        .or_else(|| {
            stream
                .client_resolve
                .as_ref()
                .and_then(|resolve| resolve.service.as_deref())
        })
}

fn service_cached(stream: &StreamItem, resolve: Option<&StreamClientResolve>) -> Option<bool> {
    match stream.debrid_cache_status.as_ref().map(|status| status.state) {
        Some(StreamDebridCacheState::Cached) => Some(true),
        Some(StreamDebridCacheState::NotCached) => Some(false),
        _ => resolve.and_then(|resolve| resolve.is_cached),
    }
}

fn stream_type(stream: &StreamItem, resolve: Option<&StreamClientResolve>) -> String {
    let kind = resolve.and_then(|resolve| resolve.kind.as_deref());
    if stream.debrid_cache_status.is_some() || kind.is_some_and(|kind| kind.eq_ignore_ascii_case("debrid")) {
        "Debrid".into()
    } else if kind.is_some_and(|kind| kind.eq_ignore_ascii_case("torrent")) {
        "p2p".into()
    } else {
        kind.unwrap_or_default().to_owned()
    }
}

fn two_digits(value: i32) -> String {
    format!("{value:02}")
}

pub(crate) fn language_emoji(language: &str) -> String {
    match language.to_lowercase().as_str() {
        "en" | "eng" | "english" => "GB",
        "hi" | "hin" | "hindi" => "IN",
        "ml" | "mal" | "malayalam" => "IN",
        "ta" | "tam" | "tamil" => "IN",
        "te" | "tel" | "telugu" => "IN",
        "ja" | "jpn" | "japanese" => "JP",
        "ko" | "kor" | "korean" => "KR",
        "fr" | "fre" | "fra" | "french" => "FR",
        "es" | "spa" | "spanish" => "ES",
        "de" | "ger" | "deu" | "german" => "DE",
        "it" | "ita" | "italian" => "IT",
        "multi" => "Multi",
        _ => return language.to_owned(),
    }
    .to_owned()
}

fn text_list(values: impl IntoIterator<Item = String>) -> TemplateValue {
    TemplateValue::List(values.into_iter().map(TemplateValue::Text).collect())
}

fn labels_unless_unknown<T: Copy>(values: &[T], label: impl Fn(T) -> &'static str) -> TemplateValue {
    text_list(
        values
            .iter()
            .map(|value| label(*value))
            .filter(|label| !label.eq_ignore_ascii_case("Unknown"))
            .map(str::to_owned),
    )
}

/// `buildValues`.
fn build_values(stream: &StreamItem, facts: &DebridStreamFacts) -> TemplateValues {
    let resolve = stream.client_resolve.as_ref();
    let raw = resolve
        .and_then(|resolve| resolve.stream.as_ref())
        .and_then(|inner| inner.raw.as_ref());
    let parsed = raw.and_then(|raw| raw.parsed.as_ref());
    let seasons: Vec<i32> = parsed.map(|p| p.seasons.clone()).unwrap_or_default();
    let episodes: Vec<i32> = parsed.map(|p| p.episodes.clone()).unwrap_or_default();
    let season = resolve
        .and_then(|r| r.season)
        .or_else(|| seasons.first().copied());
    let episode = resolve
        .and_then(|r| r.episode)
        .or_else(|| episodes.first().copied());
    let edition = parsed.and_then(|p| p.edition.clone()).or_else(|| {
        let p = parsed?;
        let words: Vec<&str> = [
            (p.extended == Some(true)).then_some("extended"),
            (p.theatrical == Some(true)).then_some("theatrical"),
            (p.remastered == Some(true)).then_some("remastered"),
            (p.unrated == Some(true)).then_some("unrated"),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!words.is_empty()).then(|| words.join(" "))
    });
    let season_episode: Vec<String> = match (season, episode) {
        (Some(season), Some(episode)) => vec![format!("S{}E{}", two_digits(season), two_digits(episode))],
        _ if seasons.is_empty() || episodes.is_empty() => Vec::new(),
        _ => seasons
            .iter()
            .flat_map(|s| {
                episodes
                    .iter()
                    .map(move |e| format!("S{}E{}", two_digits(*s), two_digits(*e)))
            })
            .collect(),
    };
    let languages: Vec<String> = match parsed.map(|p| &p.languages) {
        Some(languages) if !languages.is_empty() => languages.clone(),
        _ => facts
            .languages
            .iter()
            .map(|language| language.code().to_owned())
            .collect(),
    };
    let badge_names: Vec<String> = stream.badges.iter().map(|badge| badge.name.clone()).collect();
    let unless_unknown = |label: &'static str| {
        TemplateValue::from((!label.eq_ignore_ascii_case("Unknown")).then(|| label.to_owned()))
    };
    let mut values = TemplateValues::new();
    values.insert(
        "stream.title",
        TemplateValue::from(
            parsed
                .and_then(|p| p.parsed_title.clone())
                .or_else(|| resolve.and_then(|r| r.title.clone()))
                .or_else(|| stream.title.clone()),
        ),
    );
    values.insert(
        "stream.year",
        TemplateValue::from(parsed.and_then(|p| p.year).map(i64::from)),
    );
    values.insert("stream.season", TemplateValue::from(season.map(i64::from)));
    values.insert("stream.episode", TemplateValue::from(episode.map(i64::from)));
    values.insert(
        "stream.seasons",
        TemplateValue::List(
            seasons
                .iter()
                .map(|s| TemplateValue::Int(i64::from(*s)))
                .collect(),
        ),
    );
    values.insert(
        "stream.episodes",
        TemplateValue::List(
            episodes
                .iter()
                .map(|e| TemplateValue::Int(i64::from(*e)))
                .collect(),
        ),
    );
    values.insert("stream.seasonEpisode", text_list(season_episode));
    values.insert(
        "stream.formattedEpisodes",
        TemplateValue::Text(
            episodes
                .iter()
                .map(|e| format!("E{}", two_digits(*e)))
                .collect::<Vec<_>>()
                .join(" | "),
        ),
    );
    values.insert(
        "stream.formattedSeasons",
        TemplateValue::Text(
            seasons
                .iter()
                .map(|s| format!("S{}", two_digits(*s)))
                .collect::<Vec<_>>()
                .join(" | "),
        ),
    );
    values.insert("stream.resolution", unless_unknown(facts.resolution.label()));
    values.insert("stream.library", TemplateValue::Bool(false));
    values.insert("stream.quality", unless_unknown(facts.quality.label()));
    values.insert(
        "stream.visualTags",
        labels_unless_unknown(&facts.visual_tags, DebridStreamVisualTag::label),
    );
    values.insert(
        "stream.audioTags",
        labels_unless_unknown(&facts.audio_tags, DebridStreamAudioTag::label),
    );
    values.insert(
        "stream.audioChannels",
        labels_unless_unknown(&facts.audio_channels, DebridStreamAudioChannel::label),
    );
    values.insert(
        "stream.languageEmojis",
        text_list(languages.iter().map(|language| language_emoji(language))),
    );
    values.insert("stream.languages", text_list(languages));
    values.insert(
        "stream.size",
        facts.size.map_or(TemplateValue::Null, TemplateValue::Bytes),
    );
    values.insert(
        "stream.folderSize",
        raw.and_then(|raw| raw.folder_size)
            .map_or(TemplateValue::Null, TemplateValue::Bytes),
    );
    values.insert("stream.encode", unless_unknown(facts.encode.label()));
    values.insert(
        "stream.indexer",
        TemplateValue::from(
            raw.and_then(|raw| raw.indexer.clone())
                .or_else(|| raw.and_then(|raw| raw.tracker.clone()))
                .or_else(|| stream.source_name.clone()),
        ),
    );
    values.insert(
        "stream.network",
        TemplateValue::from(
            parsed
                .and_then(|p| p.network.clone())
                .or_else(|| raw.and_then(|raw| raw.network.clone())),
        ),
    );
    values.insert(
        "stream.releaseGroup",
        TemplateValue::from(Some(facts.release_group.clone()).filter(|group| !group.trim().is_empty())),
    );
    values.insert(
        "stream.duration",
        TemplateValue::from(parsed.and_then(|p| p.duration)),
    );
    values.insert("stream.edition", TemplateValue::from(edition));
    values.insert(
        "stream.filename",
        TemplateValue::from(
            raw.and_then(|raw| raw.filename.clone())
                .or_else(|| resolve.and_then(|r| r.filename.clone()))
                .or_else(|| stream.behavior_hints.filename.clone())
                .or_else(|| {
                    stream
                        .debrid_cache_status
                        .as_ref()
                        .and_then(|status| status.cached_name.clone())
                }),
        ),
    );
    values.insert("stream.regexMatched", text_list(badge_names.clone()));
    values.insert("stream.rseMatched", text_list(badge_names));
    values.insert("stream.type", TemplateValue::Text(stream_type(stream, resolve)));
    values.insert(
        "service.cached",
        TemplateValue::from(service_cached(stream, resolve)),
    );
    values.insert(
        "service.shortName",
        TemplateValue::Text(provider_short_name(service_id(stream))),
    );
    values.insert(
        "service.name",
        TemplateValue::Text(provider_display_name(service_id(stream))),
    );
    values.insert("addon.name", TemplateValue::Text(stream.addon_name.clone()));
    values
}

#[cfg(test)]
mod tests;
